//! Continuity repair for loopback capture.
//!
//! WASAPI loopback delivers nothing while the endpoint is idle, and its packets carry the device
//! time of their first frame. The timeline turns that into a gapless stream: it fills idle periods
//! with silence and, when packets resume, trims or pads them by their timestamps so the stream
//! never runs ahead of or behind the device clock.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Admission {
    /// Frames to discard from the start of the packet, already covered by synthesized silence.
    pub skip_frames: usize,
    /// Frames of silence to emit before the packet, to cover a gap.
    pub pad_frames: usize,
}

#[derive(Debug, Clone)]
pub struct Timeline {
    rate: f64,
    tolerance: f64,
    next: Option<f64>,
}

impl Timeline {
    /// `tolerance` is the timestamp jitter, in seconds, accepted without correction.
    pub fn new(rate: u32, tolerance: f64) -> Self {
        Self {
            rate: f64::from(rate),
            tolerance,
            next: None,
        }
    }

    /// Time of the frame that would come next, if the stream has started.
    pub const fn next_time(&self) -> Option<f64> {
        self.next
    }

    pub fn reset(&mut self) {
        self.next = None;
    }

    /// Accounts for a packet of `frames` frames whose first frame was captured at `time`.
    pub fn admit(&mut self, time: f64, frames: usize) -> Admission {
        let end = time + frames as f64 / self.rate;
        let Some(expected) = self.next else {
            self.next = Some(end);
            return Admission::default();
        };

        let gap = time - expected;
        let admission = if gap > self.tolerance {
            Admission {
                skip_frames: 0,
                pad_frames: (gap * self.rate).round() as usize,
            }
        } else if gap < -self.tolerance {
            Admission {
                skip_frames: ((-gap * self.rate).round() as usize).min(frames),
                pad_frames: 0,
            }
        } else {
            Admission::default()
        };

        self.next = Some(end.max(expected));
        admission
    }

    /// Advances the timeline to `until` with silence, returning the frames to emit.
    ///
    /// Used when no packet arrived for a while, so downstream consumers keep a steady stream.
    pub fn fill_until(&mut self, until: f64) -> usize {
        let Some(next) = self.next else {
            return 0;
        };
        if until <= next {
            return 0;
        }
        let frames = ((until - next) * self.rate + 1e-6).floor() as usize;
        self.next = Some(next + frames as f64 / self.rate);
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn first_packet_starts_the_stream() {
        let mut t = Timeline::new(RATE, 0.001);
        assert_eq!(t.admit(10.0, 480), Admission::default());
        assert!((t.next_time().unwrap() - 10.01).abs() < 1e-12);
    }

    #[test]
    fn contiguous_packets_pass_through() {
        let mut t = Timeline::new(RATE, 0.001);
        t.admit(10.0, 480);
        for k in 1..100 {
            let jitter = if k % 2 == 0 { 0.0002 } else { -0.0002 };
            assert_eq!(
                t.admit(10.0 + 0.01 * f64::from(k) + jitter, 480),
                Admission::default()
            );
        }
    }

    #[test]
    fn gap_is_padded() {
        let mut t = Timeline::new(RATE, 0.001);
        t.admit(10.0, 480);
        let a = t.admit(10.05, 480);
        assert_eq!(a.pad_frames, 1920);
        assert_eq!(a.skip_frames, 0);
    }

    #[test]
    fn silence_fill_then_overlap_is_trimmed() {
        let mut t = Timeline::new(RATE, 0.001);
        t.admit(10.0, 480);
        assert_eq!(t.fill_until(10.11), 4800);
        let a = t.admit(10.1, 480);
        assert_eq!(a.skip_frames, 480);
        assert_eq!(a.pad_frames, 0);
        let b = t.admit(10.11, 480);
        assert_eq!(b, Admission::default());
    }

    #[test]
    fn fill_before_start_does_nothing() {
        let mut t = Timeline::new(RATE, 0.001);
        assert_eq!(t.fill_until(100.0), 0);
        assert!(t.next_time().is_none());
    }

    #[test]
    fn fill_does_not_move_backwards() {
        let mut t = Timeline::new(RATE, 0.001);
        t.admit(10.0, 480);
        assert_eq!(t.fill_until(9.0), 0);
        assert!((t.next_time().unwrap() - 10.01).abs() < 1e-12);
    }
}
