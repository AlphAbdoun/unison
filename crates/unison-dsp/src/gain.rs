//! Click-free gain changes.

pub fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

pub fn linear_to_db(linear: f32) -> f32 {
    if linear <= 1e-6 {
        -120.0
    } else {
        20.0 * linear.log10()
    }
}

/// Gain that moves linearly to its target over a fixed ramp, applied per frame.
#[derive(Debug, Clone)]
pub struct SmoothedGain {
    current: f32,
    target: f32,
    step: f32,
    ramp_frames: f32,
}

impl SmoothedGain {
    pub fn new(sample_rate: u32, ramp_seconds: f32, initial: f32) -> Self {
        Self {
            current: initial,
            target: initial,
            step: 0.0,
            ramp_frames: (sample_rate as f32 * ramp_seconds).max(1.0),
        }
    }

    pub fn set_target(&mut self, target: f32) {
        if (target - self.target).abs() > f32::EPSILON {
            self.target = target;
            self.step = (target - self.current) / self.ramp_frames;
        }
    }

    /// Jumps to zero immediately and ramps back to the target, used after a stream discontinuity.
    pub fn restart_from_silence(&mut self) {
        self.current = 0.0;
        self.step = self.target / self.ramp_frames;
    }

    pub const fn current(&self) -> f32 {
        self.current
    }

    pub fn apply(&mut self, interleaved: &mut [f32], channels: usize) {
        for frame in interleaved.chunks_exact_mut(channels) {
            if self.step.abs() > 0.0 {
                self.current += self.step;
                let reached = (self.step > 0.0 && self.current >= self.target)
                    || (self.step < 0.0 && self.current <= self.target);
                if reached {
                    self.current = self.target;
                    self.step = 0.0;
                }
            }
            for sample in frame {
                *sample *= self.current;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibel_round_trip() {
        for db in [-60.0, -12.0, -6.0, 0.0, 6.0] {
            assert!((linear_to_db(db_to_linear(db)) - db).abs() < 1e-4);
        }
        assert!((db_to_linear(-6.0) - 0.501_187).abs() < 1e-5);
        assert_eq!(linear_to_db(0.0), -120.0);
    }

    #[test]
    fn ramps_without_overshoot() {
        let mut g = SmoothedGain::new(1000, 0.01, 1.0);
        g.set_target(0.0);
        let mut buf = vec![1.0; 20];
        g.apply(&mut buf, 1);
        for pair in buf.windows(2) {
            assert!(pair[1] <= pair[0]);
        }
        assert_eq!(buf[19], 0.0);
        assert_eq!(g.current(), 0.0);
    }

    #[test]
    fn restart_fades_in() {
        let mut g = SmoothedGain::new(1000, 0.01, 0.5);
        g.restart_from_silence();
        let mut buf = vec![1.0; 2 * 12];
        g.apply(&mut buf, 2);
        assert!(buf[0] > 0.0 && buf[0] < 0.1);
        assert_eq!(buf[0], buf[1]);
        assert!((buf[22] - 0.5).abs() < 1e-6);
    }
}
