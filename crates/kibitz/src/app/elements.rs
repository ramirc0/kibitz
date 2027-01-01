//! The small parts that pages, boxes and panes are made of.

use gpui::{
    AnyElement, App, Bounds, BoxShadow, DispatchPhase, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, SharedString, Stateful, Styled, Window, black,
    canvas, div, hsla, img, linear_color_stop, linear_gradient, point, px, relative, white,
};
use gpui_component::input::{Input, InputState};

use crate::icons::{Icon, icon};
use crate::info::{Info, short};
use crate::record::State;
use crate::room::Images;
use crate::theme::Theme;

/// Text that says less than what is beside it.
pub fn small(theme: &Theme) -> Pixels {
    (theme.size - px(1.0)).max(px(12.0))
}

/// A key as it is written on a keyboard.
fn cap(key: impl Into<SharedString>, theme: &Theme) -> Div {
    let size = (theme.size - px(1.5)).max(px(11.0));
    div()
        .flex_none()
        .px(theme.scaled(5.0))
        .font(theme.code_font.clone())
        .text_size(size)
        .line_height(size * 1.48)
        .rounded(theme.radius / 2.0)
        .child(key.into())
}

/// A key in a pane.
pub fn quiet_key(key: impl Into<SharedString>, theme: &Theme) -> Div {
    cap(key, theme).text_color(theme.dim).bg(theme.picked)
}

/// A key in a box or on a page.
pub fn key(key: impl Into<SharedString>, theme: &Theme) -> Div {
    cap(key, theme).text_color(theme.text).bg(theme.key)
}

/// A key and what it does.
pub fn tip(name: impl Into<SharedString>, does: impl Into<SharedString>, theme: &Theme) -> Div {
    div().flex().flex_none().items_center().gap(theme.scaled(5.0)).child(key(name, theme)).child(does.into())
}

/// Something that can be done here: its icon, what it is, and its key.
pub fn action(sign: Icon, typed: &'static str, does: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(typed)
        .flex()
        .flex_none()
        .items_center()
        .gap(theme.scaled(6.0))
        .cursor_pointer()
        .hover(|action| action.text_color(theme.text))
        .child(icon(sign, theme.size + px(2.0)))
        .child(does)
        .child(key(typed, theme))
}

/// A row of keys along the lower side of a box or page.
pub fn tips(tips: impl IntoIterator<Item = AnyElement>, theme: &Theme) -> Div {
    div()
        .debug_selector(|| "tips".to_owned())
        .flex_none()
        .flex()
        .flex_wrap()
        .gap_x(theme.scaled(20.0))
        .gap_y(theme.scaled(6.0))
        .px(theme.scaled(18.0))
        .py(theme.scaled(9.0))
        .text_color(theme.dim)
        .border_t_1()
        .border_color(theme.edge)
        .children(tips)
}

/// A box that lies over everything.
pub fn raised(theme: &Theme) -> Div {
    let shadow = BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.45),
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(44.0),
        spread_radius: px(0.0),
        inset: false,
    };
    div()
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(theme.size)
        .line_height(theme.line_height)
        .border_1()
        .border_color(theme.edge)
        .rounded(theme.radius)
        .shadow(vec![shadow])
        .occlude()
        .debug_selector(|| "box".to_owned())
}

/// A surface that stands out from the pane around it.
pub fn card(theme: &Theme) -> Div {
    let shadow = BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.28),
        offset: point(px(0.0), px(2.0)),
        blur_radius: px(8.0),
        spread_radius: px(0.0),
        inset: false,
    };
    let (light, dark) = (linear_color_stop(theme.picked, 0.0), linear_color_stop(theme.raised, 1.0));
    div()
        .bg(linear_gradient(180.0, light, dark))
        .border_1()
        .border_color(theme.edge)
        .rounded(theme.radius)
        .shadow(vec![shadow])
}

/// Lies over the whole area around it, with its content in the middle.
pub fn middle() -> Div {
    div().absolute().inset_0().flex().items_center().justify_center()
}

/// A card over the picture. Words can be below it, so nothing shines through.
pub fn card_over(theme: &Theme) -> Div {
    let card = div().bg(theme.over.alpha(1.0)).text_color(theme.over_text);
    card.text_size(theme.size).line_height(theme.line_height)
}

/// Something to press, with its icon.
pub fn push(sign: Icon, text: Option<&'static str>, theme: &Theme) -> Div {
    let push = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(theme.scaled(7.0))
        .h(theme.scaled(32.0))
        .min_w(theme.scaled(36.0));
    let push = push.px(theme.scaled(if text.is_some() { 12.0 } else { 8.0 })).rounded(theme.radius);
    let push = push.bg(theme.key).border_1().border_color(theme.edge).text_color(theme.text).shadow_sm();
    push.child(icon(sign, theme.scaled(16.0))).children(text)
}

/// A button in a row, which is no higher than the text beside it.
pub fn small_push(sign: Icon, theme: &Theme) -> Div {
    let push = div().flex().flex_none().items_center().justify_center().size(theme.scaled(24.0)).rounded(theme.radius);
    push.bg(theme.key).text_color(theme.dim).cursor_pointer().child(icon(sign, theme.scaled(14.0)))
}

/// A fact with the icon that stands for it.
pub fn fact(sign: Icon, text: impl Into<SharedString>, theme: &Theme) -> Div {
    let fact = div().flex().flex_none().items_center().gap(theme.scaled(5.0));
    fact.child(icon(sign, theme.size + px(1.0))).child(text.into())
}

/// What a channel streams, with its icon. A long one ends with dots.
pub fn category(name: impl Into<SharedString>, theme: &Theme) -> Div {
    let sign = div().flex_none().child(icon(Icon::Category, theme.size + px(1.0)));
    let name = div().min_w_0().truncate().child(name.into());
    div().min_w_0().flex().items_center().gap(theme.scaled(5.0)).child(sign).child(name)
}

/// How many people watch, as Twitch shows it.
pub fn viewers(count: u64, theme: &Theme) -> Div {
    fact(Icon::Viewers, short(count), theme).text_color(theme.recording)
}

/// A word that belongs to something, on a surface of its own.
pub fn chip(text: impl Into<SharedString>, theme: &Theme) -> Div {
    let chip =
        div().flex().flex_none().items_center().h(theme.scaled(24.0)).px(theme.scaled(9.0)).rounded(theme.radius);
    chip.bg(theme.key).text_color(theme.dim).text_size(small(theme)).child(text.into())
}

/// The picture of a channel in a ring that says whether it is live.
pub fn ringed_face(info: Option<&Info>, name: &str, is_live: bool, size: Pixels, theme: &Theme, cx: &App) -> Div {
    let label = is_live.then(|| {
        let label = div().px(theme.scaled(6.0)).rounded(theme.scaled(4.0)).bg(theme.recording).text_color(white());
        let label = label
            .text_size(theme.scaled(10.5))
            .line_height(theme.scaled(15.0))
            .font_weight(FontWeight::BOLD)
            .child("LIVE");
        div().absolute().left_0().right_0().bottom(-theme.scaled(6.0)).flex().justify_center().child(label)
    });
    let ring = div().p(px(2.0)).border_2().rounded_full();
    let ring = ring.border_color(if is_live { theme.recording } else { theme.edge });
    // The label is beside the ring and not in it, because an edge is drawn over what it surrounds.
    div().relative().flex_none().child(ring.child(face(info, name, size, theme, cx))).children(label)
}

/// Dims the window behind a box, and keeps the mouse away from it.
pub fn over_window() -> Div {
    div().absolute().inset_0().bg(black().opacity(0.5)).occlude()
}

/// A line in which something is typed.
pub fn field(theme: &Theme) -> Div {
    div()
        .px(theme.scaled(10.0))
        .py(px(3.0))
        .bg(theme.void)
        .text_color(theme.text)
        .border_1()
        .border_color(theme.edge)
        .rounded(theme.radius)
}

/// The text of an input. An input has a height and a size of its own, which would push apart what is around it.
pub fn typed_text(input: &Entity<InputState>, size: Pixels, line_height: Pixels) -> Div {
    let input = Input::new(input).appearance(false).p_0().max_h(line_height).text_size(size).line_height(line_height);
    div().flex_1().min_w_0().child(input)
}

/// A field to search in. It has an input while the viewer types, and shows what was `wanted` before that.
pub fn search_field(input: Option<&Entity<InputState>>, wanted: &str, theme: &Theme) -> Div {
    let text = match input {
        Some(input) => typed_text(input, theme.size, theme.line_height),
        None if wanted.is_empty() => div().flex_1().text_color(theme.faint).child("Search"),
        None => div().flex_1().min_w_0().truncate().child(SharedString::from(wanted.to_owned())),
    };
    let sign = div().text_color(theme.dim).child(icon(Icon::Search, theme.size));
    let field = field(theme).flex().items_center().gap(theme.scaled(8.0)).w(theme.scaled(220.0)).cursor_pointer();
    field.child(sign).child(text).child(key("/", theme))
}

/// The same text with a capital at its start.
pub fn capitalized(text: &str) -> SharedString {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect()).into()
}

/// A heading in the font of names.
pub fn heading(text: impl Into<SharedString>, size: f32, theme: &Theme) -> Div {
    let size = theme.scaled(size);
    div().font(theme.name_font.clone()).text_size(size).line_height(size * 1.3).child(text.into())
}

/// A bar that is filled up to a share of its length.
pub fn bar(share: f32, theme: &Theme) -> Div {
    let filled = div().h_full().w(relative(share.clamp(0.0, 1.0))).bg(theme.current);
    div().h(theme.scaled(5.0)).bg(theme.faint).child(filled)
}

/// A switch. Where chats have frames, it is text.
pub fn switch(is_on: bool, theme: &Theme) -> Div {
    if theme.is_framed {
        let color = if is_on { theme.current } else { theme.text };
        return div().flex_none().text_color(color).child(if is_on { "[x]" } else { "[ ]" });
    }
    let round = if theme.radius > px(0.0) { theme.scaled(9.0) } else { px(0.0) };
    let knob = div().size(theme.scaled(12.0)).bg(theme.panel).rounded(round);
    let switch = div().flex_none().flex().w(theme.scaled(34.0)).h(theme.scaled(18.0)).p(px(3.0)).rounded(round);
    let switch = switch.bg(if is_on { theme.current } else { theme.faint });
    if is_on { switch.justify_end().child(knob) } else { switch.child(knob) }
}

/// One of several things to choose from.
pub fn choice(text: impl Into<SharedString>, is_chosen: bool, theme: &Theme) -> Div {
    let choice = div()
        .flex_none()
        .max_w_full()
        .truncate()
        .px(theme.scaled(10.0))
        .py(px(2.0))
        .rounded(theme.radius)
        .cursor_pointer()
        .child(text.into());
    if is_chosen {
        choice.bg(theme.current).text_color(theme.on_current)
    } else {
        choice.bg(theme.key).text_color(theme.dim)
    }
}

/// A round dot, which marks a recording.
pub fn dot(theme: &Theme) -> Div {
    div().flex_none().size(theme.scaled(7.0)).rounded_full().bg(theme.recording)
}

/// The dot of a recording, which is red only while video arrives.
pub fn recording_dot(state: State, theme: &Theme) -> Div {
    let dot = dot(theme);
    if state == State::Running { dot } else { dot.bg(theme.faint) }
}

/// A name in its font.
pub fn name(text: impl IntoElement, theme: &Theme) -> Div {
    div().font(theme.name_font.clone()).text_size(theme.size + theme.name_growth).child(text)
}

/// The picture of a channel, or its first letter while there is none.
pub fn face(info: Option<&Info>, name: &str, size: Pixels, theme: &Theme, cx: &App) -> AnyElement {
    let url = info.and_then(|info| info.face.as_ref());
    if let Some(image) = url.and_then(|url| cx.global::<Images>().0.get(url)) {
        return img(image.clone()).flex_none().size(size).rounded_full().into_any_element();
    }
    let letter = name.chars().next().unwrap_or(' ').to_uppercase().to_string();
    div()
        .flex_none()
        .size(size)
        .rounded_full()
        .bg(theme.key)
        .text_color(theme.dim)
        .text_size(size * 0.45)
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(letter)
        .into_any_element()
}

/// Hears every move and release of the mouse, also over what keeps them from the parts below.
pub fn watch_mouse(
    moves: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    releases: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                moves(event, window, cx);
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                releases(event, window, cx);
            }
        });
    };
    canvas(|_, _, _| (), listen).absolute()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{AppContext, Context, FontFallbacks, Modifiers, Render, TestAppContext};

    use super::super::player::{Area, remember};
    use super::*;

    /// A chat that keeps the mouse from the picture below it.
    struct Covered(Rc<Cell<usize>>);

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let watch = watch_mouse(
                cx.listener(|covered, _, _, _| covered.0.set(covered.0.get() + 1)),
                cx.listener(|covered, _, _, _| covered.0.set(covered.0.get() + 10)),
            );
            div().relative().size_full().child(watch).child(div().absolute().inset_0().occlude())
        }
    }

    #[gpui::test]
    fn the_mouse_is_heard_over_a_chat(cx: &mut TestAppContext) {
        let heard = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Covered(heard.clone()));
        cx.simulate_mouse_move(point(px(20.0), px(20.0)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(px(20.0), px(20.0)), MouseButton::Left, Modifiers::default());
        assert_eq!(heard.get(), 11);
    }

    /// The same field at rest and while something is typed in it.
    struct Fields {
        input: Entity<InputState>,
        theme: Theme,
        areas: [Area; 2],
    }

    impl Render for Fields {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let theme = &self.theme;
            let [at_rest, typed_in] = &self.areas;
            let column = div().flex().flex_col().items_start().text_size(theme.size).line_height(theme.line_height);
            column
                .child(search_field(None, "", theme).relative().child(remember(at_rest)))
                .child(search_field(Some(&self.input), "", theme).relative().child(remember(typed_in)))
        }
    }

    #[gpui::test]
    fn a_field_keeps_its_size_when_it_is_typed_in(cx: &mut TestAppContext) {
        for text in [include_str!("../../files/themes/quiet.kdl"), include_str!("../../tests/files/themes/paper.kdl")] {
            let theme = Theme::read(text, &FontFallbacks::from_fonts(Vec::new())).expect("a theme that ships");
            cx.update(gpui_component::init);
            let areas: [Area; 2] = Default::default();
            let drawn = areas.clone();
            cx.add_window(|window, cx| Fields { input: cx.new(|cx| InputState::new(window, cx)), theme, areas });
            cx.run_until_parked();
            let [at_rest, typed_in] = drawn.map(|area| area.get().size);
            assert!(at_rest.height > px(0.0));
            assert_eq!(at_rest, typed_in);
        }
    }
}
