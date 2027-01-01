//! Segments that two feeds want, such as those of the viewer and of a recording. Each one is downloaded once.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::moment::Moment;

/// How long a segment stays here. Feeds of one channel get to a segment within a few seconds of each other.
const KEPT: Duration = Duration::from_secs(10);

/// How long one feed waits for the download of another one. After that, it downloads the segment itself.
const PATIENCE: Duration = Duration::from_secs(3);

/// Which segment it is. All sessions of a channel list the same segments with the same dates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    /// The channel.
    pub channel: String,
    /// The name of the quality.
    pub quality: String,
    /// The date at its start.
    pub start: Moment,
}

struct Download {
    name: Name,
    began: Instant,
    /// What it brought, once it is complete.
    bytes: Option<Arc<Vec<u8>>>,
}

/// The downloads of the last seconds.
#[derive(Default)]
pub struct Downloads {
    latest: Mutex<Vec<Download>>,
    changed: Condvar,
}

impl Downloads {
    /// No downloads yet.
    pub const fn new() -> Self {
        Self { latest: Mutex::new(Vec::new()), changed: Condvar::new() }
    }

    /// The bytes of a segment, which come from `download` unless another feed has them or is about to.
    ///
    /// # Errors
    ///
    /// Fails if `download` does. Another feed then tries its own.
    pub fn once(&self, name: Name, download: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
        if let Some(bytes) = self.brought_by_another(&name) {
            return Ok(bytes.to_vec());
        }
        let result = download();
        let mut latest = self.latest();
        latest.retain(|download| download.name != name);
        if let Ok(bytes) = &result {
            latest.push(Download { name, began: Instant::now(), bytes: Some(Arc::new(bytes.clone())) });
        }
        self.changed.notify_all();
        result
    }

    /// Waits for what another feed downloads. If none does, the segment is noted as on its way.
    fn brought_by_another(&self, name: &Name) -> Option<Arc<Vec<u8>>> {
        let mut latest = self.latest();
        latest.retain(|download| download.began.elapsed() < KEPT);
        if !latest.iter().any(|download| download.name == *name) {
            latest.push(Download { name: name.clone(), began: Instant::now(), bytes: None });
            return None;
        }
        let is_on_its_way = |latest: &mut Vec<Download>| {
            latest.iter().any(|download| download.name == *name && download.bytes.is_none())
        };
        let waited = self.changed.wait_timeout_while(latest, PATIENCE, is_on_its_way);
        let latest = waited.unwrap_or_else(PoisonError::into_inner).0;
        latest.iter().find(|download| download.name == *name)?.bytes.clone()
    }

    /// Waits until no segment is on its way, but not longer than this.
    pub fn wait_for_a_pause(&self, patience: Duration) {
        let is_busy = |latest: &mut Vec<Download>| {
            latest.iter().any(|download| download.bytes.is_none() && download.began.elapsed() < KEPT)
        };
        drop(self.changed.wait_timeout_while(self.latest(), patience, is_busy));
    }

    fn latest(&self) -> MutexGuard<'_, Vec<Download>> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::thread;

    use anyhow::bail;

    use super::*;

    fn name(second: i64) -> Name {
        Name { channel: "ferry".to_owned(), quality: "1080p60".to_owned(), start: Moment(second * 1_000_000) }
    }

    #[test]
    fn two_feeds_download_a_segment_once() {
        let (downloads, count) = (Downloads::new(), AtomicU32::new(0));
        let download = || {
            count.fetch_add(1, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(50));
            Ok(vec![1, 2, 3])
        };
        thread::scope(|scope| {
            let feeds = [0, 1].map(|_| scope.spawn(|| downloads.once(name(0), download).expect("the segment")));
            assert_eq!(feeds.map(|feed| feed.join().expect("no panic")), [[1, 2, 3], [1, 2, 3]]);
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
        downloads.once(name(2), download).expect("another segment");
        assert_eq!(count.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn others_wait_while_a_segment_is_on_its_way() {
        let downloads = Downloads::new();
        let waited = |patience| {
            let begun = Instant::now();
            downloads.wait_for_a_pause(patience);
            begun.elapsed()
        };
        assert!(waited(PATIENCE) < Duration::from_millis(50));
        let is_on_its_way = std::sync::Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                downloads.once(name(0), || {
                    is_on_its_way.wait();
                    thread::sleep(Duration::from_millis(200));
                    Ok(vec![1])
                })
            });
            is_on_its_way.wait();
            assert!(waited(Duration::from_millis(50)) < Duration::from_millis(150), "not longer than it may");
            assert!(waited(PATIENCE) < Duration::from_secs(1), "the segment is here");
        });
        assert!(waited(PATIENCE) < Duration::from_millis(50));
    }

    #[test]
    fn a_failed_download_is_no_answer_for_the_other_feed() {
        let downloads = Downloads::new();
        let is_on_its_way = std::sync::Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                let failed = downloads.once(name(0), || {
                    is_on_its_way.wait();
                    thread::sleep(Duration::from_millis(50));
                    bail!("the connection broke")
                });
                assert!(failed.is_err());
            });
            is_on_its_way.wait();
            let asked = Instant::now();
            assert_eq!(downloads.once(name(0), || Ok(vec![4])).expect("its own download"), [4]);
            assert!(asked.elapsed() < PATIENCE, "it does not wait in vain");
        });
    }
}
