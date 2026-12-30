//! Emotes that move, also in a window without the focus.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{
    App, Corners, EntityId, Global, Image, InteractiveElement, IntoElement, ParentElement, Pixels, RenderImage,
    RenderOnce, Styled, Window, canvas, div, img,
};

/// Pictures that ask for less show for this long, as in browsers.
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

/// The shortest time between two redraws for the sake of emotes.
const LEAST_WAIT: Duration = Duration::from_millis(20);

/// When all emotes began to move. The same emote moves in step everywhere.
static BEGINNING: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When each view has to be drawn again, because an emote in it shows its next picture.
#[derive(Default)]
struct Due(HashMap<EntityId, Instant>);

impl Global for Due {}

/// Draws the views again in which an emote has moved on.
pub fn redraw_due(now: Instant, cx: &mut App) {
    let due: Vec<EntityId> =
        cx.default_global::<Due>().0.extract_if(|_, due| *due <= now).map(|(view, _)| view).collect();
    due.into_iter().for_each(|view| cx.notify(view));
}

/// An image that moves, if it has more than one picture.
#[derive(IntoElement)]
pub struct Moving {
    pub image: Arc<Image>,
    pub height: Pixels,
    /// An image that would be wider than this gets smaller.
    pub most_width: Option<Pixels>,
}

impl RenderOnce for Moving {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(decoded) = self.image.use_render_image(window, cx) else {
            return div().size(self.height);
        };
        let size = decoded.size(0);
        let shape = size.width.0 as f32 / size.height.0.max(1) as f32;
        let width = (self.height * shape).min(self.most_width.unwrap_or(Pixels::MAX));
        let height = width / shape.max(f32::EPSILON);
        if decoded.frame_count() < 2 || cx.reduce_motion() {
            return div().debug_selector(|| "emote".to_owned()).child(img(decoded).w(width).h(height));
        }
        let draw = move |bounds, (), window: &mut Window, cx: &mut App| {
            let now = Instant::now();
            let (shown, rest) = picture_at(now - *BEGINNING, &delays(&decoded));
            if let Err(error) = window.paint_image(bounds, bounds, Corners::default(), decoded, shown, false) {
                log::warn!("an emote is not drawn: {error:#}");
            }
            let next = now + rest.max(LEAST_WAIT);
            let due = cx.default_global::<Due>().0.entry(window.current_view()).or_insert(next);
            *due = next.min(*due);
        };
        div().debug_selector(|| "emote".to_owned()).child(canvas(|_, _, _| (), draw).w(width).h(height))
    }
}

/// How long each picture shows.
fn delays(image: &RenderImage) -> Vec<Duration> {
    let delays = (0..image.frame_count()).map(|picture| Duration::from(image.delay(picture)));
    delays.map(|delay| if delay <= Duration::from_millis(10) { DEFAULT_DELAY } else { delay }).collect()
}

/// Which picture shows after `elapsed`, and for how long it still does.
fn picture_at(elapsed: Duration, delays: &[Duration]) -> (usize, Duration) {
    let round = delays.iter().sum::<Duration>().as_nanos().max(1);
    let mut left = Duration::from_nanos((elapsed.as_nanos() % round) as u64);
    for (picture, delay) in delays.iter().enumerate() {
        if left < *delay {
            return (picture, *delay - left);
        }
        left -= *delay;
    }
    (0, DEFAULT_DELAY)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, ImageFormat, Render, VisualTestContext};

    use super::*;

    /// Two pictures of one point, 50 ms each.
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
        \x21\xf9\x04\0\x05\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x4c\x01\0\x3b";

    struct Emote(Arc<Image>, usize);

    impl Render for Emote {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.1 += 1;
            Moving { image: self.0.clone(), height: gpui::px(10.0), most_width: None }
        }
    }

    #[test]
    fn each_picture_shows_for_its_time() {
        let delays = [30, 50].map(Duration::from_millis);
        let at = |millis| picture_at(Duration::from_millis(millis), &delays);
        assert_eq!(at(0), (0, Duration::from_millis(30)));
        assert_eq!(at(35), (1, Duration::from_millis(45)));
        assert_eq!(at(80), (0, Duration::from_millis(30)));
        assert_eq!(picture_at(Duration::from_secs(1), &[]).0, 0);
    }

    #[gpui::test]
    fn emotes_move_in_a_window_without_the_focus(cx: &mut gpui::TestAppContext) {
        let image = Arc::new(Image::from_bytes(ImageFormat::Gif, GIF.to_vec()));
        let window = cx.add_window(|_, _| Emote(image, 0));
        cx.run_until_parked();
        VisualTestContext::from_window(window.into(), cx).deactivate_window();
        for _ in 0..3 {
            let before = window.read_with(cx, |emote, _| emote.1).expect("an open window");
            cx.update(|cx| redraw_due(Instant::now() + Duration::from_secs(1), cx));
            cx.run_until_parked();
            let after = window.read_with(cx, |emote, _| emote.1).expect("an open window");
            assert!(after > before, "drawn {after} times");
        }
    }
}
