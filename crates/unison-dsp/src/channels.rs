//! Channel layout conversion between the engine's stereo bus and device layouts.
//!
//! Channel order follows the WAVEFORMATEXTENSIBLE convention: FL, FR, FC, LFE, BL, BR, SL, SR.

use std::f32::consts::FRAC_1_SQRT_2;

#[derive(Debug, Clone)]
pub struct ChannelMap {
    inputs: usize,
    outputs: usize,
    matrix: Vec<f32>,
    identity: bool,
}

impl ChannelMap {
    pub fn new(inputs: usize, outputs: usize) -> Self {
        assert!(inputs > 0 && outputs > 0, "channel counts must be positive");
        let to_stereo = to_stereo(inputs);
        let from_stereo = from_stereo(outputs);
        let mut matrix = vec![0.0; outputs * inputs];
        for o in 0..outputs {
            for i in 0..inputs {
                matrix[o * inputs + i] = (0..2)
                    .map(|s| from_stereo[o * 2 + s] * to_stereo[s * inputs + i])
                    .sum();
            }
        }
        let identity = inputs == outputs && inputs <= 2;
        Self {
            inputs,
            outputs,
            matrix,
            identity,
        }
    }

    pub const fn inputs(&self) -> usize {
        self.inputs
    }

    pub const fn outputs(&self) -> usize {
        self.outputs
    }

    /// Converts interleaved frames. `output` must hold the same number of frames as `input`.
    pub fn apply(&self, input: &[f32], output: &mut [f32]) {
        if self.identity {
            output.copy_from_slice(input);
            return;
        }
        for (src, dst) in input
            .chunks_exact(self.inputs)
            .zip(output.chunks_exact_mut(self.outputs))
        {
            for (o, sample) in dst.iter_mut().enumerate() {
                let row = &self.matrix[o * self.inputs..(o + 1) * self.inputs];
                *sample = row.iter().zip(src).map(|(c, v)| c * v).sum();
            }
        }
    }
}

fn to_stereo(inputs: usize) -> Vec<f32> {
    let mut m = vec![0.0; 2 * inputs];
    match inputs {
        1 => {
            m[0] = 1.0;
            m[1] = 1.0;
        }
        2 => {
            m[0] = 1.0;
            m[3] = 1.0;
        }
        _ => {
            for i in 0..inputs {
                let (left, right) = match i {
                    0 => (1.0, 0.0),
                    1 => (0.0, 1.0),
                    2 => (FRAC_1_SQRT_2, FRAC_1_SQRT_2),
                    4 | 6 => (FRAC_1_SQRT_2, 0.0),
                    5 | 7 => (0.0, FRAC_1_SQRT_2),
                    _ => (0.0, 0.0),
                };
                m[i] = left;
                m[inputs + i] = right;
            }
            for row in m.chunks_exact_mut(inputs) {
                let sum: f32 = row.iter().sum();
                if sum > 1.0 {
                    for c in row.iter_mut() {
                        *c /= sum;
                    }
                }
            }
        }
    }
    m
}

fn from_stereo(outputs: usize) -> Vec<f32> {
    let mut m = vec![0.0; outputs * 2];
    if outputs == 1 {
        m[0] = 0.5;
        m[1] = 0.5;
    } else {
        m[0] = 1.0;
        m[3] = 1.0;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_is_identity() {
        let map = ChannelMap::new(2, 2);
        let mut out = [0.0; 4];
        map.apply(&[0.1, 0.2, 0.3, 0.4], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn stereo_to_mono_averages() {
        let map = ChannelMap::new(2, 1);
        let mut out = [0.0; 2];
        map.apply(&[1.0, 0.0, 0.4, 0.6], &mut out);
        assert_eq!(out, [0.5, 0.5]);
    }

    #[test]
    fn mono_feeds_both_sides() {
        let map = ChannelMap::new(1, 2);
        let mut out = [0.0; 4];
        map.apply(&[0.3, -0.2], &mut out);
        assert_eq!(out, [0.3, 0.3, -0.2, -0.2]);
    }

    #[test]
    fn surround_downmix_does_not_clip() {
        let map = ChannelMap::new(6, 2);
        let mut out = [0.0; 2];
        map.apply(&[1.0; 6], &mut out);
        assert!(out[0] <= 1.0 + 1e-6 && out[1] <= 1.0 + 1e-6);
        assert!((out[0] - out[1]).abs() < 1e-6);
        let mut lfe_only = [0.0; 2];
        map.apply(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], &mut lfe_only);
        assert_eq!(lfe_only, [0.0, 0.0]);
    }

    #[test]
    fn stereo_to_surround_uses_front_pair() {
        let map = ChannelMap::new(2, 8);
        let mut out = [9.0; 8];
        map.apply(&[0.25, 0.75], &mut out);
        assert_eq!(out, [0.25, 0.75, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    }
}
