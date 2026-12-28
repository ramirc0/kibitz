//! The small parts that pages, boxes and panes are made of.

use gpui::{
    AnyElement, App, BoxShadow, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Styled, canvas, div, fill, hsla, img, point, px, relative,
};

use crate::info::Info;
use crate::look::Look;
use crate::room::Images;

/// The messages in ten seconds that fill a small graph to its upper side.
const BUSIEST: f32 = 130.0;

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

/// How fast a chat moves, as bars. The ones of all channels have the same scale.
pub fn graph(messages: Vec<f32>, color: Hsla) -> impl IntoElement {
    let heights = messages.into_iter().map(|count| (count.ln_1p() / BUSIEST.ln_1p()).clamp(0.07, 1.0)).collect();
    bars(heights, color)
}

/// Bars from the lower side up to a share of the height.
pub fn bars(heights: Vec<f32>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |area, (), window, _| {
            let step = area.size.width / heights.len().max(1) as f32;
            for (place, height) in heights.iter().enumerate() {
                let height = area.size.height * *height;
                let origin = point(area.left() + step * place as f32, area.bottom() - height);
                window.paint_quad(fill(gpui::Bounds::new(origin, gpui::size(step * 0.67, height)), color));
            }
        },
    )
    .size_full()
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
