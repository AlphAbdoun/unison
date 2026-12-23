//! Seqlock that publishes the capture timeline to sink threads.
//!
//! A sink needs two values that change together: how many frames are in its ring and the capture
//! time of the newest one. Reading them separately would sometimes pair a new count with an old
//! time and add a whole packet of error. The capture thread brackets every write with sequence
//! increments, and readers retry until they see the same even sequence on both sides.

use std::sync::atomic::{fence, AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct CaptureClock {
    sequence: AtomicU64,
    end_time: AtomicU64,
}

impl CaptureClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a write. Call [`CaptureClock::publish`] once the rings hold the new frames.
    pub fn begin(&self) {
        self.sequence.fetch_add(1, Ordering::Relaxed);
        fence(Ordering::Release);
    }

    /// Ends a write. `end_time` is the capture time just after the newest frame, in seconds.
    pub fn publish(&self, end_time: f64) {
        self.end_time.store(end_time.to_bits(), Ordering::Relaxed);
        self.sequence.fetch_add(1, Ordering::Release);
    }

    /// Reads `observe()` and the end time as one consistent pair.
    ///
    /// Returns `None` before the first publish.
    pub fn read<T>(&self, mut observe: impl FnMut() -> T) -> Option<(T, f64)> {
        loop {
            let before = self.sequence.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let value = observe();
            let time = f64::from_bits(self.end_time.load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            if self.sequence.load(Ordering::Relaxed) == before {
                return (before > 0).then_some((value, time));
            }
        }
    }
}

/// An `f64` that can be shared between threads.
#[derive(Debug, Default)]
pub struct AtomicF64(AtomicU64);

impl AtomicF64 {
    pub fn new(value: f64) -> Self {
        Self(AtomicU64::new(value.to_bits()))
    }

    pub fn load(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn store(&self, value: f64) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }
}

/// An `f32` peak accumulator: writers raise it, the reader takes and resets it.
#[derive(Debug, Default)]
pub struct PeakCell(std::sync::atomic::AtomicU32);

impl PeakCell {
    pub fn raise(&self, value: f32) {
        let bits = value.max(0.0).to_bits();
        self.0.fetch_max(bits, Ordering::Relaxed);
    }

    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    #[test]
    fn nothing_before_first_publish() {
        let clock = CaptureClock::new();
        assert!(clock.read(|| 0).is_none());
        clock.begin();
        clock.publish(1.5);
        assert_eq!(clock.read(|| 7), Some((7, 1.5)));
    }

    #[test]
    fn readers_never_see_torn_pairs() {
        let clock = Arc::new(CaptureClock::new());
        let count = Arc::new(AtomicUsize::new(0));
        let writer = {
            let clock = Arc::clone(&clock);
            let count = Arc::clone(&count);
            std::thread::spawn(move || {
                for i in 1..=200_000_usize {
                    clock.begin();
                    count.store(i, Ordering::Relaxed);
                    clock.publish(i as f64);
                }
            })
        };
        let mut checked = 0;
        while checked < 200_000 {
            if let Some((n, t)) = clock.read(|| count.load(Ordering::Relaxed)) {
                assert_eq!(n as f64, t);
            }
            checked += 1;
        }
        writer.join().unwrap();
    }

    #[test]
    fn peak_cell_takes_the_maximum() {
        let cell = PeakCell::default();
        cell.raise(0.2);
        cell.raise(0.7);
        cell.raise(0.4);
        assert_eq!(cell.take(), 0.7);
        assert_eq!(cell.take(), 0.0);
    }
}
