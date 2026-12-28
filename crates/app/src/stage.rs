//! Made-up channels that are live without a network, for pictures of the app.
//!
//! They come from a folder. In it, `channels.json` says what they stream and who chats, and each one has a folder with
//! its video, cut into files that start with a keyframe.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use chrono::{TimeDelta, Utc};
use gpui::{Image, ImageFormat, Rgba, SharedString};
use serde::Deserialize;

use crate::chat::{Event, Line, Piece};
use crate::info::Info;
use crate::moment::Moment;
use crate::recording::Recording;
use crate::segment::Segment;

/// Seconds of video that are there when the app starts.
const HISTORY: f64 = 90.0;

static STAGE: OnceLock<Stage> = OnceLock::new();

struct Stage {
    folder: PathBuf,
    channels: BTreeMap<String, Channel>,
    /// The first moment of every channel.
    start: Moment,
}

/// What a channel streams, and who chats in it.
#[derive(Deserialize)]
struct Channel {
    name: String,
    title: String,
    category: String,
    tags: Vec<SharedString>,
    viewers: u64,
    /// Minutes since the stream began.
    minutes: i64,
    /// Chatters with their colors and what they write, evenly spread over the time.
    chat: Vec<(String, String, String)>,
}

/// Lets the channels in `folder` be live from now on.
pub fn open(folder: &Path) -> Result<()> {
    let file = folder.join("channels.json");
    let text = fs::read_to_string(&file).with_context(|| file.display().to_string())?;
    let channels = serde_json::from_str(&text)?;
    let _ = STAGE.set(Stage { folder: folder.to_owned(), channels, start: Moment::now() + -HISTORY });
    Ok(())
}

/// The stream of a made-up channel, if there is a stage.
pub fn stream(name: &str) -> Option<Result<Recording>> {
    let stage = STAGE.get()?;
    let segments = || {
        let mut files: Vec<PathBuf> =
            fs::read_dir(stage.folder.join(name))?.map(|file| Ok(file?.path())).collect::<Result<_>>()?;
        files.retain(|file| file.extension().is_some_and(|kind| kind == "ts"));
        files.sort();
        let mut start = stage.start;
        let read = files.iter().map(|file| {
            let segment = Segment::read(fs::read(file)?, start, 2.0)?;
            start = segment.end();
            Ok(segment)
        });
        read.collect::<Result<Vec<_>>>()
    };
    Some(segments().and_then(|warm| Ok(Recording::live(warm, segments()?))))
}

/// What Twitch would say about the made-up channels.
pub fn events() -> Vec<Event> {
    let Some(stage) = STAGE.get() else { return Vec::new() };
    let mut events = Vec::new();
    for (login, channel) in &stage.channels {
        let face = fs::read(stage.folder.join(login).join("face.png")).ok().map(|bytes| {
            let url = SharedString::from(format!("stage/{login}"));
            events.push(Event::Image(url.clone(), Arc::new(Image::from_bytes(ImageFormat::Png, bytes))));
            url
        });
        let info = Info {
            name: channel.name.clone().into(),
            title: channel.title.clone().into(),
            category: channel.category.clone().into(),
            cover: None,
            tags: channel.tags.clone(),
            viewers: channel.viewers,
            since: Some(Utc::now() - TimeDelta::minutes(channel.minutes)),
            face,
        };
        events.push(Event::Info(login.clone(), info));
        let pause = HISTORY / channel.chat.len() as f64;
        for (place, (name, color, text)) in channel.chat.iter().enumerate() {
            let line = Line {
                id: format!("{login}-{place}"),
                chatter: name.clone(),
                login: name.to_lowercase(),
                name: name.clone().into(),
                color: Rgba::try_from(color.as_str()).ok().map(Into::into),
                pieces: text.split(' ').map(|word| Piece::Word(word.to_owned().into())).collect(),
                text: text.clone(),
                sent: (stage.start + place as f64 * pause).0 / 1000,
                ..Line::default()
            };
            events.push(Event::Message(login.clone(), line));
        }
    }
    events
}
