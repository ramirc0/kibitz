//! Recording a stream while it runs, watched or not.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use recorder::{Library, Outcome};

use crate::channel::{EndOnDrop, Stream};
use crate::moment::Moment;
use crate::segment::Shelf;
use crate::source::Quality;

/// Seconds of a stream that wait in memory while the disk is busy.
const KEPT: f64 = 60.0;

/// Bytes per second that a recording expects before it knows better. 1080p60 takes about this much.
pub const RATE: f64 = 1_000_000.0;

/// Records a stream in full quality until it ends or the returned handle is dropped.
pub fn record(stream: Arc<Stream>, name: &str, library: &Arc<Library>) -> EndOnDrop {
    let end = EndOnDrop::default();
    let shelf = Arc::new(Shelf::new(KEPT, None, "a recording".to_owned()));
    let (name, library, ended) = (name.to_owned(), library.clone(), end.0.clone());
    thread::spawn({
        let (shelf, ended) = (shelf.clone(), ended.clone());
        move || {
            if let Err(error) = stream.source.follow(Quality::Full, &shelf, None, &ended) {
                log::warn!("a recording lost its stream: {error:#}");
            }
            ended.store(true, Ordering::Relaxed);
        }
    });
    thread::spawn(move || {
        if let Err(error) = write(&shelf, &library, &name, &ended) {
            log::error!("the recording of {name} failed: {error:#}");
        }
    });
    end
}

fn write(shelf: &Shelf, library: &Arc<Library>, name: &str, ended: &AtomicBool) -> Result<()> {
    let mut recording = library.record(name, RATE);
    let mut last = Outcome::Saved;
    let mut next = Moment(0);
    while !ended.load(Ordering::Relaxed) {
        let Some(segment) = shelf.at(next, Duration::from_millis(500)) else { continue };
        let outcome = recording.write(&segment.bytes, segment.duration)?;
        if outcome != last {
            log::info!("the recording of {name}: {outcome:?}");
            last = outcome;
        }
        next = segment.end();
    }
    Ok(())
}
