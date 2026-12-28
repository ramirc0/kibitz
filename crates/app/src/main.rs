//! Throwaway prototype of a Twitch client that changes channels as fast as an editor changes buffers.

mod app;
mod channel;
mod chat;
mod decoder;
mod file;
mod icons;
mod info;
mod keys;
mod layout;
mod live;
mod look;
mod measure;
mod moment;
mod picture;
mod playback;
mod record;
mod recording;
mod room;
mod script;
mod segment;
mod setup;
mod sound;
mod source;
mod windowless;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Keystroke, Modifiers, SharedString, WindowHandle, WindowOptions};

use app::{App, Start};
use chat::{Event, Line};
use icons::Icons;
use room::Images;
use setup::Setup;

/// A Twitch client that changes channels as fast as an editor changes buffers.
#[derive(Parser)]
struct Arguments {
    /// Channels to open, or recordings as `WARM:FULL`.
    #[arg(required = true)]
    channels: Vec<String>,
    /// The layout. Without one, a page asks.
    #[arg(long)]
    layout: Option<SharedString>,
    /// The look. Without one, F8 goes through them.
    #[arg(long)]
    look: Option<SharedString>,
    /// The folder with the layouts, looks and keys. They count as soon as they are saved.
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/files"))]
    files: PathBuf,
    /// Words that mark a message as a mention.
    #[arg(long, value_delimiter = ',')]
    highlight: Vec<String>,
    /// Start without sound.
    #[arg(long)]
    mute: bool,
    /// Type these keys after eight seconds, such as `g t Escape i`, one every 300 ms.
    #[arg(long)]
    keys: Option<String>,
    /// Stop after this many seconds and print the measurements.
    #[arg(long)]
    seconds: Option<f64>,
    /// Change to the next channel this many times, then stop and print the measurements.
    #[arg(long, default_value_t = 0)]
    changes: u32,
    /// Record these channels from the start.
    #[arg(long, value_delimiter = ',', requires = "recordings")]
    record: Vec<String>,
    /// The folder for recordings, which must exist.
    #[arg(long)]
    recordings: Option<PathBuf>,
    /// Add this many made-up messages per second to the first chat.
    #[arg(long, default_value_t = 0)]
    flood: u32,
    /// Decode without a window, for a computer whose screen is locked. Takes --seconds and --changes.
    #[arg(long)]
    windowless: bool,
    /// After that time, open these channels too, one each minute.
    #[arg(long, value_delimiter = ',')]
    more: Vec<String>,
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,app=info")).init();
    ffmpeg_next::init()?;
    let arguments = Arguments::parse();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    return_large_blocks();
    if arguments.windowless {
        return windowless::measure(&arguments.channels, arguments.seconds.unwrap_or(20.0), arguments.changes);
    }
    let setup = Setup::open(&arguments.files, script::fallback_fonts())?;
    gpui_platform::application().with_assets(Icons).run(move |cx| {
        gpui_component::init(cx);
        cx.set_global(Images::default());
        cx.spawn(async move |cx| {
            if let Err(error) = run(arguments, setup, cx).await {
                log::error!("{error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// Makes the allocator hand segments of video back to the system as soon as they are dropped.
///
/// By default, glibc raises this limit whenever a larger block is freed. It then kept 120 MB more after eight minutes.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn return_large_blocks() {
    // SAFETY: `mallopt` only changes a setting, and no other thread runs yet.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024) };
}

/// Opens the window. Ends with it, or with the measurement if one was asked for.
async fn run(arguments: Arguments, setup: Setup, cx: &mut AsyncApp) -> Result<()> {
    // Video goes on at full rate while another window has the focus.
    let options = WindowOptions { inactive_frame_interval: None, ..WindowOptions::default() };
    let start = Start {
        channels: arguments.channels.clone(),
        layout: arguments.layout.clone(),
        look: arguments.look.clone(),
        highlights: arguments.highlight.clone(),
        recordings: arguments.recordings.clone(),
        is_muted: arguments.mute,
    };
    let window = cx.update(|cx| {
        cx.open_window(options, move |window, cx| {
            let app = cx.new(|cx| App::open(setup, start, window, cx).expect("the app can start"));
            App::follow_the_display(app.clone(), window);
            app
        })
    });
    let window = window.await?;
    if arguments.seconds.is_some() || arguments.changes > 0 || arguments.keys.is_some() {
        measure(window, &arguments, cx).await?;
        cx.update(|cx| cx.quit());
    }
    Ok(())
}

/// Goes from channel to channel, waits, and prints what the window has shown.
async fn measure(window: WindowHandle<App>, arguments: &Arguments, cx: &mut AsyncApp) -> Result<()> {
    let executor = cx.background_executor().clone();
    let pause = |seconds| executor.timer(Duration::from_secs_f64(seconds));
    // Every channel needs its first segments.
    pause(8.0).await;
    window.update(cx, |app, _, _| {
        for name in &arguments.record {
            app.record(name);
        }
    })?;
    for key in arguments.keys.iter().flat_map(|keys| keys.split(' ')) {
        let key = keystroke(key);
        AnyWindowHandle::from(window).update(cx, |_, window, cx| window.dispatch_keystroke(key, cx))?;
        pause(0.3).await;
    }
    if arguments.flood > 0 {
        flood(window, arguments, cx);
    }
    let next = keystroke("L");
    // A typed handle would hold on to the app while the key reaches it.
    let keyboard = AnyWindowHandle::from(window);
    for change in 0..arguments.changes {
        keyboard.update(cx, |_, window, cx| window.dispatch_keystroke(next.clone(), cx))?;
        // Long enough for the best quality, but not in step with the segments.
        pause(1.9 + f64::from(change % 7) * 0.13).await;
    }
    pause(arguments.seconds.unwrap_or(0.0)).await;
    let print = |cx: &mut AsyncApp| {
        window.update(cx, |app, window, cx| {
            app.collect(window, cx);
            app.measurements.print();
        })
    };
    print(cx)?;
    for name in &arguments.more {
        println!("\none more: {name}");
        window.update(cx, |app, _, cx| app.open_channel(name, cx))?;
        pause(60.0).await;
        print(cx)?;
    }
    Ok(())
}

/// The key press behind a name such as `G`, `Ctrl-d` or `Space`.
fn keystroke(name: &str) -> Keystroke {
    let (control, name) = name.strip_prefix("Ctrl-").map_or((false, name), |name| (true, name));
    let is_letter = name.chars().count() == 1;
    let shift = is_letter && name.chars().any(char::is_uppercase);
    let key_char = (is_letter && !control).then(|| name.to_owned());
    Keystroke { modifiers: Modifiers { control, shift, ..Modifiers::default() }, key: name.to_lowercase(), key_char }
}

/// Adds made-up messages to the first chat, in bunches as they arrive from Twitch.
fn flood(window: WindowHandle<App>, arguments: &Arguments, cx: &AsyncApp) {
    const BUNCHES: u32 = 20;
    let (channel, count) = (arguments.channels[0].clone(), arguments.flood.div_ceil(BUNCHES));
    cx.spawn(async move |cx| {
        for bunch in 0.. {
            cx.background_executor().timer(Duration::from_secs(1) / BUNCHES).await;
            let messages =
                (0..count).map(|number| Event::Message(channel.clone(), Line::made_up(bunch * count + number)));
            if window.update(cx, |app, _, cx| app.hear(messages.collect(), cx)).is_err() {
                return;
            }
        }
    })
    .detach();
}
