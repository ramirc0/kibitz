//! A Twitch client that changes channels as fast as an editor changes buffers.

mod account;
mod alerts;
mod app;
mod autostart;
mod awake;
mod badges;
mod channel;
mod chat;
mod copies;
mod decoder;
mod downloads;
mod emoji;
mod file;
mod filter;
mod hint;
mod icons;
mod info;
mod instance;
mod keys;
mod layout;
mod live;
mod log_file;
mod measure;
mod media;
mod memory;
mod moment;
mod moving;
mod mp4;
mod picture;
mod place;
mod playback;
mod priority;
mod program;
mod record;
mod recording;
mod room;
mod saved;
mod scheme;
mod script;
mod segment;
#[cfg(test)]
mod server;
mod settings;
mod setup;
mod shell;
mod sound;
mod source;
mod stage;
mod still;
mod theme;
// Only Linux has something in the tray that asks for anything.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod tray;
mod updates;
mod watching;
mod windowless;

use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Result};
use clap::Parser;
use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Entity, Keystroke, Modifiers, QuitMode, SharedString, WindowHandle,
    WindowOptions,
};

use app::{App, Start, rules};
use channel::{DELAY, SHORT_DELAY};
use chat::{Event, Line};
use icons::Icons;
use instance::{Answer, Call, Request, Socket};
use log_file::Log;
use memory::Memory;
use program::Program;
use room::Images;
use setup::{Setup, cache_folder, config_folder, log_path, state_folder};
use shell::ShellCommand;

/// A Twitch client that changes channels as fast as an editor changes buffers.
#[derive(Parser)]
#[command(name = "kibitz", version, args_conflicts_with_subcommands = true)]
struct Arguments {
    #[command(subcommand)]
    command: Option<ShellCommand>,
    /// Channels to open. Without any, those of last time open.
    channels: Vec<String>,
    /// The layout.
    #[arg(long)]
    layout: Option<SharedString>,
    /// The theme.
    #[arg(long)]
    theme: Option<SharedString>,
    /// Start without sound.
    #[arg(long)]
    mute: bool,
    /// The volume, from 0 to 100.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
    volume: Option<u8>,
    /// Go on with the channels of last time, whatever the settings say. A restart of the app asks for this.
    #[arg(long, hide = true)]
    resume: bool,
    /// Type these keys after eight seconds, such as `g t Escape i`, one every 300 ms.
    #[arg(long, hide = true)]
    keys: Option<String>,
    /// Stop after this many seconds and print the measurements.
    #[arg(long, hide = true)]
    seconds: Option<f64>,
    /// Change to the next channel this many times, then stop and print the measurements.
    #[arg(long, hide = true, default_value_t = 0)]
    changes: u32,
    /// Record these channels from the start.
    #[arg(long, hide = true, value_delimiter = ',')]
    record: Vec<String>,
    /// Add this many made-up messages per second to the first chat.
    #[arg(long, hide = true, default_value_t = 0)]
    flood: u32,
    /// Decode without a window, for a computer whose screen is locked. Takes --seconds and --changes.
    #[arg(long, hide = true)]
    windowless: bool,
    /// Decode without a window as close to the stream as the app gets with low latency.
    #[arg(long, hide = true, requires = "windowless")]
    low_latency: bool,
    /// Start without a window, to record the channels that are on the list. Starting the app again opens one.
    #[arg(long)]
    background: bool,
    /// Show the made-up channels from this folder, for pictures of the app.
    #[arg(long, hide = true)]
    stage: Option<PathBuf>,
    /// After that time, open these channels too, one each minute.
    #[arg(long, hide = true, value_delimiter = ',')]
    more: Vec<String>,
}

impl Arguments {
    /// What an app that runs already is asked for, instead of a second one.
    fn request(&self) -> Request {
        if self.background { Request::Status } else { Request::Open(self.channels.clone()) }
    }

    fn is_measurement(&self) -> bool {
        self.seconds.is_some() || self.changes > 0 || self.keys.is_some()
    }
}

fn main() -> ExitCode {
    let mut arguments = Arguments::parse();
    let done = match arguments.command.take() {
        Some(command) => command.run(),
        None => start(arguments),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the app, or hands the channels to the one that runs.
fn start(arguments: Arguments) -> Result<()> {
    let program = Program::running();
    let log = Log::start();
    ffmpeg_next::init()?;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    return_large_blocks();
    if let Some(folder) = &arguments.stage {
        stage::open(folder)?;
    }
    if arguments.windowless {
        let delay = if arguments.low_latency { SHORT_DELAY } else { DELAY };
        return windowless::measure(&arguments.channels, arguments.seconds.unwrap_or(20.0), arguments.changes, delay);
    }
    #[cfg(unix)]
    outlive_the_terminal();
    let (sender, calls) = mpsc::unbounded();
    // A measurement stands beside the app that the viewer uses.
    let _socket = if arguments.is_measurement() {
        None
    } else {
        let file = state_folder().join("socket");
        let mut tries = 0..200;
        loop {
            if let Some(answer) = instance::ask(&file, &arguments.request())? {
                return answer.map(drop).map_err(anyhow::Error::msg);
            }
            if let Some(socket) = Socket::open(&file, sender.clone())? {
                break Some(socket);
            }
            // Another app starts in this very moment.
            tries.next().context("Another app runs, and does not answer")?;
            thread::sleep(Duration::from_millis(50));
        }
    };
    let setup = Setup::open(&config_folder(), script::fallback_fonts())?;
    if !arguments.is_measurement() {
        if let Err(error) = log.save_to(log_path(), rules(&setup.settings).floor) {
            log::warn!("the log is not saved: {error}");
        }
        log::info!("version {} starts", env!("CARGO_PKG_VERSION"));
    }
    let application = gpui_platform::application().with_assets(Icons).with_quit_mode(QuitMode::Explicit);
    // A click on the icon in the Dock.
    let reopen = sender.clone();
    application.on_reopen(move |_| drop(reopen.unbounded_send(Call::open(Vec::new()))));
    application.run(move |cx| {
        gpui_component::init(cx);
        cx.set_global(Images::default());
        cx.spawn(async move |cx| {
            if let Err(error) = run(arguments, program, setup, sender, calls, cx).await {
                log::error!("{error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// Lets the app go on when the terminal that started it closes. Its window and its icon in the tray end it.
#[cfg(unix)]
fn outlive_the_terminal() {
    // SAFETY: this only ignores a signal, and no code runs in answer to it.
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
}

/// Makes the allocator hand segments of video back to the system as soon as they are dropped.
///
/// By default, glibc raises this limit whenever a larger block is freed. It then kept 120 MB more after eight minutes.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn return_large_blocks() {
    // SAFETY: `mallopt` only changes a setting, and no other thread runs yet.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024) };
}

/// Opens the window, and answers what the app is asked for.
async fn run(
    arguments: Arguments,
    program: Program,
    setup: Setup,
    sender: UnboundedSender<Call>,
    mut calls: UnboundedReceiver<Call>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let start = Start {
        channels: arguments.channels.clone(),
        layout: arguments.layout.clone(),
        theme: arguments.theme.clone(),
        is_muted: arguments.mute,
        volume: arguments.volume.map(|percent| f32::from(percent) / 100.0),
        resumes: arguments.resume,
        memory: Memory::open(state_folder().join("remembered.kdl")),
        cache: cache_folder(),
        calls: sender,
        program,
    };
    let app = cx.update(|cx| {
        start.check(&setup)?;
        anyhow::Ok(cx.new(|cx| App::open(setup, start, cx).expect("the app can start")))
    })?;
    app.update(cx, |app, cx| {
        app.hear(stage::events(), cx);
        if !arguments.is_measurement() {
            app.follow_updates(cx);
        }
    });
    let mut window = None;
    if !arguments.background {
        window = Some(show(&app, cx).await?);
    }
    if let Some(window) = window.filter(|_| arguments.is_measurement()) {
        measure(window, &arguments, cx).await?;
        cx.update(|cx| cx.quit());
        return Ok(());
    }
    while let Some(call) = calls.next().await {
        let answer = answer(&call.request, &app, &mut window, cx).await;
        call.answer(answer);
    }
    Ok(())
}

async fn answer(
    request: &Request,
    app: &Entity<App>,
    window: &mut Option<WindowHandle<App>>,
    cx: &mut AsyncApp,
) -> Answer {
    match request {
        Request::Open(channels) => {
            open(channels, app, window, cx).await.map_err(|error| format!("{error:#}"))?;
            Ok(().into())
        }
        Request::Record(name) => app.update(cx, |app, cx| app.answer_record(name, cx)),
        Request::Stop(name) => app.update(cx, |app, cx| app.answer_stop(name.clone(), cx)),
        Request::Recordings => app.update(cx, |app, cx| app.answer_recordings(cx)).await,
        Request::Status => app.update(cx, |app, _| app.answer_status()),
        Request::Run(line) if window.is_none_or(|open| open.update(cx, |_, _, _| ()).is_err()) => {
            let has_work = app.update(cx, |app, _| app.has_work());
            match line.trim() {
                "q" | "qa" | "quit" if has_work => return Err("Still recording. Use quit!".to_owned()),
                "q" | "qa" | "quit" | "q!" | "qa!" | "quit!" => cx.update(|cx| cx.quit()),
                _ => return Err("The app has no window".to_owned()),
            }
            Ok(().into())
        }
        Request::Run(line) => {
            let answer =
                window.and_then(|open| open.update(cx, |app, window, cx| app.answer_run(line, window, cx)).ok());
            answer.unwrap_or_else(|| Err("The app has no window".to_owned()))
        }
    }
}

/// Goes to these channels, in the window that is open or in a new one.
async fn open(
    channels: &[String],
    app: &Entity<App>,
    window: &mut Option<WindowHandle<App>>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let is_open = window.is_some_and(|window| window.update(cx, |_, window, _| window.activate_window()).is_ok());
    let look = app.update(cx, |app, cx| app.look_at_program(cx));
    let window = match window.filter(|_| is_open) {
        Some(window) => {
            look.detach();
            window
        }
        None => {
            look.await;
            if app.update(cx, |app, cx| app.give_way(channels, cx)) {
                return Ok(());
            }
            *window.insert(show(app, cx).await?)
        }
    };
    window.update(cx, |app, window, cx| {
        for channel in channels {
            app.go_to(channel, window, cx);
        }
    })
}

/// Opens a window with the app in it.
async fn show(app: &Entity<App>, cx: &mut AsyncApp) -> Result<WindowHandle<App>> {
    // Video goes on at full rate while another window has the focus.
    let options =
        WindowOptions { inactive_frame_interval: None, app_id: Some("kibitz".to_owned()), ..WindowOptions::default() };
    let app = app.clone();
    let window = cx.update(|cx| {
        // It draws.
        priority::raise_this_thread();
        cx.open_window(options, move |window, cx| {
            app.update(cx, |app, cx| app.attach(window, cx));
            App::follow_the_display(app.clone(), window);
            app
        })
    });
    window.await
}

/// Goes from channel to channel, waits, and prints what the window has shown.
async fn measure(window: WindowHandle<App>, arguments: &Arguments, cx: &mut AsyncApp) -> Result<()> {
    let executor = cx.background_executor().clone();
    let pause = |seconds| executor.timer(Duration::from_secs_f64(seconds));
    // Every channel needs its first segments.
    pause(8.0).await;
    window.update(cx, |app, _, cx| {
        for name in &arguments.record {
            if let Err(error) = app.record(name, cx) {
                log::error!("{name}: {error:#}");
            }
        }
    })?;
    for key in arguments.keys.iter().flat_map(|keys| keys.split(' ')) {
        let key = keystroke(key);
        AnyWindowHandle::from(window).update(cx, |_, window, cx| window.dispatch_keystroke(key, cx))?;
        pause(0.3).await;
    }
    log::info!("all keys are typed");
    if arguments.flood > 0 {
        flood(window, arguments, cx);
    }
    let next = keystroke("J");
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

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_version_follows_the_name_of_the_program() {
        let version = Arguments::command().render_version();
        assert_eq!(version, format!("kibitz {}\n", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn a_start_in_the_background_opens_no_window() {
        let request = |line: &[&str]| Arguments::parse_from([&["kibitz"], line].concat()).request();
        assert_eq!(request(&["--background"]), Request::Status);
        assert_eq!(request(&["ferry"]), Request::Open(vec!["ferry".to_owned()]));
    }
}
