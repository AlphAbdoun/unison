//! Program material played by the simulated source.

use std::f64::consts::TAU;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// A slow chord progression with an arpeggio, for the demo.
    Music,
    /// A short pulse at the start of every second, for alignment tests.
    Clicks,
    /// Nothing plays, so the loopback endpoint delivers no packets at all.
    Idle,
}

const CHORDS: [[f64; 4]; 4] = [
    [220.00, 261.63, 329.63, 392.00],
    [174.61, 220.00, 261.63, 329.63],
    [261.63, 329.63, 392.00, 493.88],
    [196.00, 246.94, 293.66, 392.00],
];

const PULSE_SECONDS: f64 = 0.0001;

impl Program {
    /// Stereo sample at device time `t`, in seconds.
    pub fn sample(self, t: f64) -> [f32; 2] {
        match self {
            Self::Music => music(t),
            Self::Clicks => {
                let v = if t.fract() < PULSE_SECONDS { 0.9 } else { 0.0 };
                [v, v]
            }
            Self::Idle => [0.0, 0.0],
        }
    }
}

fn music(t: f64) -> [f32; 2] {
    let bar = (t / 2.0).floor() as usize % CHORDS.len();
    let chord = CHORDS[bar];
    let within = t % 2.0;
    let swell = 0.6 + 0.4 * (TAU * t / 8.0).sin();

    let mut left = 0.0;
    let mut right = 0.0;
    for (i, &f) in chord.iter().enumerate() {
        let v = (TAU * f * t).sin() + 0.3 * (TAU * f * 1.003 * t).sin();
        let pan = 0.3 + 0.4 * (i as f64 / 3.0);
        left += v * (1.0 - pan);
        right += v * pan;
    }
    let pad = 0.045 * swell * (within * 4.0).min(1.0);

    let step = (t * 4.0).floor();
    let note = chord[step as usize % 4] * 2.0;
    let age = t * 4.0 - step;
    let pluck = 0.22 * (-age * 5.0).exp() * (TAU * note * t).sin();
    let pluck_pan = if step as i64 % 2 == 0 { 0.25 } else { 0.75 };

    [
        (left * pad + pluck * (1.0 - pluck_pan)) as f32,
        (right * pad + pluck * pluck_pan) as f32,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_stays_in_range() {
        for n in 0..96_000 {
            let [l, r] = Program::Music.sample(f64::from(n) / 48_000.0);
            assert!(l.abs() < 0.9 && r.abs() < 0.9);
        }
    }

    #[test]
    fn clicks_mark_each_second() {
        assert_eq!(Program::Clicks.sample(3.0)[0], 0.9);
        assert_eq!(Program::Clicks.sample(3.5)[0], 0.0);
    }
}
