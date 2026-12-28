//! Throwaway prototype of a Twitch client that changes channels as fast as an editor changes buffers.

mod app;
mod channel;
mod chat;
mod decoder;
mod file;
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
mod source;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Keystroke, WindowHandle, WindowOptions};

use app::App;
use look::{LOOKS, Look};
use room::Images;

/// A Twitch client that changes channels as fast as an editor changes buffers.
#[derive(Parser)]
struct Arguments {
    /// Channels to open, or recordings as `WARM:FULL`.
    #[arg(required = true)]
    channels: Vec<String>,
    /// Show all channels at once.
    #[arg(long)]
    wall: bool,
    /// Stop after this many seconds and print the measurements.
    #[arg(long)]
    seconds: Option<f64>,
    /// Hop to the next channel this many times, then stop and print the measurements.
    #[arg(long, default_value_t = 0)]
    hops: u32,
    /// Record these channels from the start.
    #[arg(long, value_delimiter = ',', requires = "recordings")]
    record: Vec<String>,
    /// The folder for recordings, which must exist.
    #[arg(long)]
    recordings: Option<PathBuf>,
    /// After that time, open these channels too, one each minute.
    #[arg(long, value_delimiter = ',')]
    more: Vec<String>,
    /// How the app looks: quiet, terminal, roomy or paper.
    #[arg(long, default_value = "quiet")]
    look: String,
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,app=info")).init();
    ffmpeg_next::init()?;
    let arguments = Arguments::parse();
    let (_, look) = LOOKS.iter().find(|(name, _)| *name == arguments.look).context("no such look")?;
    let look = Look::read(look, &script::fallback_fonts())?;
    gpui_platform::application().run(move |cx| {
        cx.set_global(look);
        cx.set_global(Images::default());
        cx.spawn(async move |cx| {
            if let Err(error) = run(arguments, cx).await {
                log::error!("{error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// Opens the window. Ends with it, or with the measurement if one was asked for.
async fn run(arguments: Arguments, cx: &mut AsyncApp) -> Result<()> {
    // Video goes on at full rate while another window has the focus.
    let options = WindowOptions { inactive_frame_interval: None, ..WindowOptions::default() };
    let (names, wall, folder) = (arguments.channels.clone(), arguments.wall, arguments.recordings.clone());
    let window = cx.update(|cx| {
        cx.open_window(options, move |window, cx| {
            let app = cx.new(|cx| App::open(&names, wall, folder, window, cx).expect("chat and the folder can open"));
            App::follow_the_display(app.clone(), window);
            app
        })
    });
    let window = window.await?;
    if arguments.seconds.is_some() || arguments.hops > 0 {
        measure(window, &arguments, cx).await?;
        cx.update(|cx| cx.quit());
    }
    Ok(())
}

/// Hops from channel to channel, waits, and prints what the window has shown.
async fn measure(window: WindowHandle<App>, arguments: &Arguments, cx: &mut AsyncApp) -> Result<()> {
    let executor = cx.background_executor().clone();
    let pause = |seconds| executor.timer(Duration::from_secs_f64(seconds));
    // Every channel needs its first segments.
    pause(8.0).await;
    window.update(cx, |app, _, _| arguments.record.iter().for_each(|name| app.record(name)))?;
    let next = Keystroke::parse("l")?;
    // A typed handle would hold on to the app while the key reaches it.
    let keyboard = AnyWindowHandle::from(window);
    for hop in 0..arguments.hops {
        keyboard.update(cx, |_, window, cx| window.dispatch_keystroke(next.clone(), cx))?;
        // Long enough for the best quality, but not in step with the segments.
        pause(1.9 + f64::from(hop % 7) * 0.13).await;
    }
    pause(arguments.seconds.unwrap_or(0.0)).await;
    let mut print = |cx: &mut AsyncApp| {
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
