//! The window: which channels are open, which one is watched, and what the keys do.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::channel::mpsc::UnboundedReceiver;

use gpui::{
    AppContext, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Render, SharedString, StyleRefinement, Styled, Window, black, canvas, div, px, white,
};

use recorder::{Library, Rules};

use crate::channel::{Channel, EndOnDrop, Screen};
use crate::chat::{Chat, Event};
use crate::look::Look;
use crate::measure::Measurements;
use crate::picture::Picture;
use crate::record::record;
use crate::room::{Images, Room};
use crate::script::warm_up;

/// Seconds on a channel after which its best quality is worth the download.
const STAY: f64 = 0.3;

/// Time between two looks at chat. Busy channels bring several messages in it, and they are drawn together.
const CHAT_INTERVAL: Duration = Duration::from_millis(50);

/// An open channel, and its screen while it is visible.
struct Tab {
    channel: Channel,
    screen: Option<Screen>,
    room: Entity<Room>,
    recording: Option<EndOnDrop>,
}

/// Everything in the window.
pub struct App {
    tabs: Vec<Tab>,
    current: usize,
    /// When the viewer came to the current channel.
    since: Instant,
    /// The last picture that was shown. It stays until the next channel has one.
    last: Option<Picture>,
    /// Whether all channels are visible, or only the current one.
    wall: bool,
    refresh: Refresh,
    focus: FocusHandle,
    chat: Chat,
    library: Option<Arc<Library>>,
    /// What a measurement has collected, if one runs.
    pub measurements: Measurements,
}

/// How often the display refreshes.
struct Refresh {
    last: Instant,
    seconds: f64,
}

impl Refresh {
    fn tick(&mut self, now: Instant) {
        let passed = (now - self.last).as_secs_f64();
        if passed > 0.025 {
            log::debug!("a frame took {:.0} ms", passed * 1e3);
        }
        self.last = now;
        if (0.5..1.5).contains(&(passed / self.seconds)) {
            self.seconds += (passed - self.seconds) * 0.01;
        }
    }
}

impl App {
    /// Opens these channels and watches the first one. Recordings go to the folder `recordings`.
    pub fn open(
        names: &[String],
        wall: bool,
        recordings: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self> {
        let look = cx.global::<Look>();
        warm_up([&look.font, &look.name_font], look.size, window);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (chat, events) = Chat::open(names)?;
        Self::follow_chat(events, cx);
        let library = recordings.map(|folder| Library::open(&folder, Rules::default())).transpose()?;
        let mut app = Self {
            tabs: Vec::new(),
            current: 0,
            since: Instant::now(),
            last: None,
            wall,
            refresh: Refresh { last: Instant::now(), seconds: 1.0 / 60.0 },
            focus,
            chat,
            library,
            measurements: Measurements::default(),
        };
        for name in names {
            app.open_channel(name, cx);
        }
        Ok(app)
    }

    /// Opens one more channel.
    pub fn open_channel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.chat.join(name);
        let room = cx.new(|_| Room::new());
        self.tabs.push(Tab { channel: Channel::open(name), screen: None, room, recording: None });
    }

    /// Starts or stops the recording of a channel.
    pub fn record(&mut self, name: &str) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.channel.name == name) else { return };
        tab.recording = match (&tab.recording, tab.channel.stream(), &self.library) {
            (None, Some(stream), Some(library)) => Some(record(stream, name, library)),
            _ => None,
        };
    }

    /// Hands messages to their rooms.
    fn follow_chat(mut events: UnboundedReceiver<Event>, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(CHAT_INTERVAL).await;
                let mut arrived = Vec::new();
                while let Ok(event) = events.try_recv() {
                    arrived.push(event);
                }
                if app.update(cx, |app, cx| app.hear(arrived, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn hear(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let rooms: HashMap<_, _> = self.tabs.iter().map(|tab| (tab.channel.name.as_str(), &tab.room)).collect();
        for event in events {
            let (channel, change): (_, Box<dyn FnOnce(&mut Room)>) = match event {
                Event::Message(channel, line) => (channel, Box::new(|room| room.add(line))),
                Event::Removed(channel, id) => (channel, Box::new(move |room| room.remove(|line| line.id == id))),
                Event::Cleared(channel, chatter) => (
                    channel,
                    Box::new(move |room| {
                        room.remove(|line| chatter.as_ref().is_none_or(|chatter| line.chatter == *chatter))
                    }),
                ),
                Event::Emote(url, image) => {
                    cx.global_mut::<Images>().0.insert(url, image);
                    self.tabs[self.current].room.update(cx, |_, cx| cx.notify());
                    continue;
                }
            };
            if let Some(room) = rooms.get(channel.as_str()) {
                room.update(cx, |room, cx| {
                    change(room);
                    cx.notify();
                });
            }
        }
    }

    /// Redraws at each refresh of the display for which a new picture is due.
    pub fn follow_the_display(app: Entity<Self>, window: &Window) {
        window.on_next_frame(move |window, cx| {
            let now = Instant::now();
            app.update(cx, |app, cx| {
                app.refresh.tick(now);
                app.open_screens(now);
                if app.tabs.iter().any(|tab| tab.screen.as_ref().is_some_and(|screen| screen.is_due(now))) {
                    cx.notify();
                }
            });
            Self::follow_the_display(app, window);
        });
    }

    /// Opens the screens of visible channels, closes the others, and sharpens the one that is watched.
    fn open_screens(&mut self, now: Instant) {
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if index != self.current && !self.wall {
                tab.screen = None;
            } else if tab.screen.is_none() {
                tab.screen = tab.channel.stream().and_then(Screen::open);
            }
        }
        if (now - self.since).as_secs_f64() > STAY
            && let Some(screen) = &mut self.tabs[self.current].screen
        {
            screen.sharpen();
        }
    }

    /// Watches the channel at `index`.
    pub fn hop_to(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.current {
            self.current = index;
            self.since = Instant::now();
            self.open_screens(self.since);
            self.measurements.hop(self.since);
            cx.notify();
        }
    }

    fn press(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        match event.keystroke.key.as_str() {
            "l" => self.hop_to((self.current + 1) % count, cx),
            "h" => self.hop_to((self.current + count - 1) % count, cx),
            "w" => self.wall = !self.wall,
            _ => {}
        }
    }

    /// Writes down what the screens have shown so far.
    pub fn collect(&mut self, window: &Window, cx: &gpui::App) {
        self.measurements.refresh = self.refresh.seconds;
        self.measurements.copied = window.gpu_frames_failed();
        self.measurements.punctuality = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let screen = tab.screen.as_ref()?;
                Some((tab.channel.name.clone(), screen.is_sharp(), screen.punctuality()))
            })
            .collect();
        self.measurements.messages =
            self.tabs.iter().map(|tab| (tab.channel.name.clone(), tab.room.read(cx).count())).collect();
    }
}

/// Draws a picture, or nothing while there is none.
fn screen(picture: Option<Picture>) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            if let Some(picture) = picture {
                picture.paint(bounds, window);
            }
        },
    )
}

impl Render for App {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (now, refresh, current) = (self.refresh.last, self.refresh.seconds, self.current);
        let room = self.tabs[current].room.clone();
        let mut large = None;
        let mut small = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let picture = tab.screen.as_mut().and_then(|screen| screen.picture(now, refresh));
            if index == current {
                let sharp = tab.screen.as_ref().is_some_and(Screen::is_sharp);
                self.measurements.show(picture.as_ref(), sharp, now);
                large = picture;
            } else if self.wall {
                small.push(screen(picture).flex_1());
            }
        }
        if large.is_some() {
            self.last = large;
        }
        let names = self.tabs.iter().enumerate().map(|(index, tab)| {
            let name = div().px_2().child(SharedString::from(tab.channel.name.clone()));
            if index == current { name.text_color(white()) } else { name.text_color(gpui::opaque_grey(0.5, 1.0)) }
        });
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::press))
            .size_full()
            .flex()
            .flex_col()
            .bg(black())
            .child(div().flex().children(names))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(screen(self.last.clone()).flex_1())
                            .child(div().h(gpui::relative(if self.wall { 0.25 } else { 0.0 })).flex().children(small)),
                    )
                    .child(div().w(px(340.0)).h_full().child(room.cached(StyleRefinement::default().size_full()))),
            )
    }
}
