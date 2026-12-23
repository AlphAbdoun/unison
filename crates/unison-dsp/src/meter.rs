//! Level metering for the interface.

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MeterReading {
    pub peak: [f32; 2],
    pub rms: [f32; 2],
}

/// Accumulates peak and RMS for a stereo signal between two readings.
#[derive(Debug, Clone, Default)]
pub struct Meter {
    peak: [f32; 2],
    sum_squares: [f64; 2],
    frames: u64,
}

impl Meter {
    pub fn process(&mut self, stereo: &[f32]) {
        for frame in stereo.chunks_exact(2) {
            for (c, &v) in frame.iter().enumerate() {
                let a = v.abs();
                if a > self.peak[c] {
                    self.peak[c] = a;
                }
                self.sum_squares[c] += f64::from(v) * f64::from(v);
            }
            self.frames += 1;
        }
    }

    /// Returns the levels since the last call and starts a new window.
    pub fn take(&mut self) -> MeterReading {
        let rms = if self.frames == 0 {
            [0.0; 2]
        } else {
            let n = self.frames as f64;
            [
                (self.sum_squares[0] / n).sqrt() as f32,
                (self.sum_squares[1] / n).sqrt() as f32,
            ]
        };
        let reading = MeterReading {
            peak: self.peak,
            rms,
        };
        *self = Self::default();
        reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_peak_and_rms() {
        let mut m = Meter::default();
        let signal: Vec<f32> = (0..4800)
            .flat_map(|n| {
                let v = (std::f32::consts::TAU * n as f32 / 48.0).sin();
                [v, v * 0.5]
            })
            .collect();
        m.process(&signal);
        let r = m.take();
        assert!((r.peak[0] - 1.0).abs() < 1e-3);
        assert!((r.rms[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert!((r.rms[1] - std::f32::consts::FRAC_1_SQRT_2 / 2.0).abs() < 1e-3);
        assert_eq!(m.take(), MeterReading::default());
    }
}
