//! Throwaway prototype of a Twitch client that changes channels as fast as an editor changes buffers.

mod app;
mod channel;
mod decoder;
mod live;
mod measure;
mod moment;
mod picture;
mod playback;
mod recording;
mod segment;
mod source;

use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Keystroke, WindowHandle, WindowOptions};

use app::App;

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
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,app=info")).init();
    ffmpeg_next::init()?;
    let arguments = Arguments::parse();
    gpui_platform::application().run(move |cx| {
        let window = cx.open_window(WindowOptions::default(), move |window, cx| {
            let app = cx.new(|cx| App::new(&arguments.channels, arguments.wall, window, cx));
            App::follow_the_display(app.clone(), window);
            app
        });
        cx.spawn(async move |cx| {
            let result = match window.await {
                Ok(window) if arguments.seconds.is_some() || arguments.hops > 0 => {
                    measure(window, arguments.seconds.unwrap_or(0.0), arguments.hops, cx).await
                }
                Ok(_) => return,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                log::error!("{error:#}");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    Ok(())
}

/// Hops from channel to channel, waits, and prints what the window has shown.
async fn measure(window: WindowHandle<App>, seconds: f64, hops: u32, cx: &mut AsyncApp) -> Result<()> {
    let executor = cx.background_executor().clone();
    let pause = |seconds| executor.timer(Duration::from_secs_f64(seconds));
    // Every channel needs its first segments.
    pause(8.0).await;
    let next = Keystroke::parse("l")?;
    // A typed handle would hold on to the app while the key reaches it.
    let keyboard = AnyWindowHandle::from(window);
    for hop in 0..hops {
        keyboard.update(cx, |_, window, cx| window.dispatch_keystroke(next.clone(), cx))?;
        // Long enough for the best quality, but not in step with the segments.
        pause(1.9 + f64::from(hop % 7) * 0.13).await;
    }
    pause(seconds).await;
    window.update(cx, |app, window, _| {
        app.collect(window);
        app.measurements.print();
    })
}
