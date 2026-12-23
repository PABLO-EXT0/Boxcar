use std::collections::VecDeque;
use std::time::Duration;

use tokio::time::Instant;

/// Where a transfer stands.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    /// Bytes on the other side, or here, including the file in flight.
    pub bytes_done: u64,
    /// Bytes of every file still part of the transfer.
    pub bytes_total: u64,
    pub files_done: u32,
    pub files_total: u32,
    /// The file in flight and how far it is.
    pub current: Option<(u32, u64)>,
    /// Measured over the last few seconds. 0 while paused.
    pub bytes_per_sec: u64,
}

const WINDOW: Duration = Duration::from_secs(3);

/// Speed from the bytes that actually crossed the link.
#[derive(Debug, Default)]
pub(crate) struct Meter {
    moved: u64,
    samples: VecDeque<(Instant, u64)>,
}

impl Meter {
    pub fn add(&mut self, bytes: u64) {
        self.moved += bytes;
    }

    pub fn reset(&mut self) {
        self.samples.clear();
    }

    pub fn sample(&mut self, now: Instant) -> u64 {
        self.samples.push_back((now, self.moved));
        while self.samples.len() > 2 && now - self.samples[1].0 >= WINDOW {
            self.samples.pop_front();
        }
        let (then, before) = self.samples[0];
        let secs = (now - then).as_secs_f64();
        if secs < 0.05 {
            0
        } else {
            ((self.moved - before) as f64 / secs) as u64
        }
    }
}
