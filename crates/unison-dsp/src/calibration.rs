//! Acoustic latency measurement.
//!
//! A probe made of logarithmic sine sweeps is played on one output while a microphone records.
//! Each sweep is located in the recording with band-limited GCC-PHAT: the cross-spectrum is
//! divided by its magnitude, which turns the correlation into a sharp peak even when the
//! headphone driver and the microphone colour the sound heavily. Several sweeps are combined by
//! their median, and their agreement decides whether the measurement can be trusted.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeSpec {
    pub start_hz: f64,
    pub end_hz: f64,
    /// Length of one sweep, in seconds.
    pub sweep_seconds: f64,
    /// Peak amplitude, linear.
    pub amplitude: f64,
    pub bursts: usize,
    /// Time between the starts of consecutive sweeps, in seconds.
    pub spacing: f64,
    /// Silence before the first sweep, in seconds.
    pub lead_in: f64,
    /// Longest latency searched for, in seconds.
    pub max_latency: f64,
}

impl Default for ProbeSpec {
    fn default() -> Self {
        Self {
            start_hz: 300.0,
            end_hz: 6_000.0,
            sweep_seconds: 0.35,
            amplitude: 0.35,
            bursts: 3,
            spacing: 0.9,
            lead_in: 0.3,
            max_latency: 0.6,
        }
    }
}

impl ProbeSpec {
    /// Offset of burst `k` from the start of the sequence, in seconds.
    pub fn burst_offset(&self, k: usize) -> f64 {
        self.lead_in + k as f64 * self.spacing
    }

    /// Duration of the whole sequence including the tail needed to catch the last sweep.
    pub fn total_seconds(&self) -> f64 {
        self.burst_offset(self.bursts.saturating_sub(1)) + self.sweep_seconds + self.max_latency
    }
}

/// A probe sequence rendered at one sample rate.
#[derive(Debug, Clone)]
pub struct Probe {
    spec: ProbeSpec,
    rate: u32,
    sweep: Vec<f32>,
}

impl Probe {
    pub fn new(spec: ProbeSpec, rate: u32) -> Self {
        Self {
            spec,
            rate,
            sweep: render_sweep(&spec, rate),
        }
    }

    pub const fn spec(&self) -> &ProbeSpec {
        &self.spec
    }

    pub const fn rate(&self) -> u32 {
        self.rate
    }

    pub fn sweep(&self) -> &[f32] {
        &self.sweep
    }

    pub fn total_frames(&self) -> usize {
        (self.spec.total_seconds() * f64::from(self.rate)).ceil() as usize
    }

    /// Sample of the full sequence at `frame`, silence outside the sweeps.
    pub fn sample(&self, frame: usize) -> f32 {
        let t = frame as f64 / f64::from(self.rate);
        for k in 0..self.spec.bursts {
            let start = self.spec.burst_offset(k);
            if t >= start {
                let index = ((t - start) * f64::from(self.rate)).round() as usize;
                if index < self.sweep.len() {
                    return self.sweep[index];
                }
            }
        }
        0.0
    }
}

fn render_sweep(spec: &ProbeSpec, rate: u32) -> Vec<f32> {
    let rate = f64::from(rate);
    let frames = (spec.sweep_seconds * rate).round() as usize;
    let k = (spec.end_hz / spec.start_hz).ln();
    let fade = (0.01 * rate) as usize;
    (0..frames)
        .map(|n| {
            let t = n as f64 / rate;
            let phase = 2.0 * PI * spec.start_hz * spec.sweep_seconds / k
                * ((t / spec.sweep_seconds * k).exp() - 1.0);
            let edge = n.min(frames - 1 - n);
            let envelope = if edge < fade {
                0.5 - 0.5 * (PI * edge as f64 / fade as f64).cos()
            } else {
                1.0
            };
            (spec.amplitude * envelope * phase.sin()) as f32
        })
        .collect()
}

/// Result of a calibration run.
#[derive(Debug, Clone, PartialEq)]
pub struct Estimate {
    /// Median latency from the reference instant to the microphone, in seconds.
    pub latency: f64,
    /// Difference between the largest and smallest burst estimate, in seconds.
    pub spread: f64,
    /// 0 to 1. Below [`LatencyEstimator::ACCEPT`] the result should not be applied.
    pub confidence: f64,
    pub bursts: Vec<f64>,
}

impl Estimate {
    pub fn accepted(&self) -> bool {
        self.confidence >= LatencyEstimator::ACCEPT
    }
}

#[derive(Debug)]
pub struct LatencyEstimator {
    spec: ProbeSpec,
    rate: u32,
    reference: Vec<f32>,
}

impl LatencyEstimator {
    /// Lowest confidence at which an estimate is applied.
    pub const ACCEPT: f64 = 0.5;

    /// `mic_rate` is the sample rate of the recordings this estimator will analyse.
    pub fn new(spec: ProbeSpec, mic_rate: u32) -> Self {
        Self {
            spec,
            rate: mic_rate,
            reference: render_sweep(&spec, mic_rate),
        }
    }

    /// Locates every sweep in `recording`.
    ///
    /// `sequence_offset` is the time, in seconds from the first recorded sample, at which the
    /// probe sequence would be heard if the output had no latency beyond what the PC accounts for.
    /// Returns `None` when the recording is too short to contain any sweep.
    pub fn estimate(&self, recording: &[f32], sequence_offset: f64) -> Option<Estimate> {
        let rate = f64::from(self.rate);
        let mut latencies = Vec::with_capacity(self.spec.bursts);
        let mut sharpness = Vec::with_capacity(self.spec.bursts);
        let guard = 0.02;

        for k in 0..self.spec.bursts {
            let expected = sequence_offset + self.spec.burst_offset(k);
            let start_time = (expected - guard).max(0.0);
            let start = (start_time * rate) as usize;
            let len = ((self.spec.max_latency + guard + self.spec.sweep_seconds) * rate) as usize;
            if start >= recording.len() {
                continue;
            }
            let end = (start + len).min(recording.len());
            let segment = &recording[start..end];
            if segment.len() < self.reference.len() {
                continue;
            }
            let (lag, peak_ratio) = self.locate(segment);
            latencies.push(start_time + lag / rate - expected);
            sharpness.push(peak_ratio);
        }

        if latencies.is_empty() {
            return None;
        }

        let mut sorted = latencies.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[sorted.len() / 2];
        let spread = sorted[sorted.len() - 1] - sorted[0];
        let weakest = sharpness.iter().copied().fold(f64::INFINITY, f64::min);

        let sharp_score = ((weakest - 6.0) / 10.0).clamp(0.0, 1.0);
        let spread_score = (1.0 - spread / 0.004).clamp(0.0, 1.0);
        let coverage = latencies.len() as f64 / self.spec.bursts as f64;

        Some(Estimate {
            latency: median,
            spread,
            confidence: sharp_score * spread_score * coverage,
            bursts: latencies,
        })
    }

    /// Returns the fractional lag of the sweep inside `segment` and the peak-to-RMS ratio.
    fn locate(&self, segment: &[f32]) -> (f64, f64) {
        let n = (segment.len() + self.reference.len()).next_power_of_two();
        let mut planner = FftPlanner::<f32>::new();
        let forward = planner.plan_fft_forward(n);
        let inverse = planner.plan_fft_inverse(n);

        let mut x = to_complex(&self.reference, n);
        let mut y = to_complex(segment, n);
        forward.process(&mut x);
        forward.process(&mut y);

        let bin_hz = f64::from(self.rate) / n as f64;
        let low = (self.spec.start_hz / bin_hz).floor() as usize;
        let high = ((self.spec.end_hz / bin_hz).ceil() as usize).min(n / 2);

        let mut cross = vec![Complex32::new(0.0, 0.0); n];
        for bin in low..=high {
            let product = y[bin] * x[bin].conj();
            let magnitude = product.norm();
            if magnitude > 1e-12 {
                let whitened = product / magnitude;
                cross[bin] = whitened;
                if bin != 0 && bin != n / 2 {
                    cross[n - bin] = whitened.conj();
                }
            }
        }
        inverse.process(&mut cross);

        let max_lag = segment.len() - self.reference.len();
        let corr: Vec<f64> = cross[..=max_lag].iter().map(|c| f64::from(c.re)).collect();
        let (peak_index, peak) = corr
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0));

        let rms = (corr.iter().map(|v| v * v).sum::<f64>() / corr.len() as f64).sqrt();
        let ratio = if rms > 0.0 { peak / rms } else { 0.0 };

        let refined = if peak_index > 0 && peak_index < max_lag {
            let (before, at, after) =
                (corr[peak_index - 1], corr[peak_index], corr[peak_index + 1]);
            let denom = before - 2.0 * at + after;
            if denom.abs() > 1e-12 {
                peak_index as f64 + 0.5 * (before - after) / denom
            } else {
                peak_index as f64
            }
        } else {
            peak_index as f64
        };

        (refined, ratio)
    }
}

fn to_complex(signal: &[f32], n: usize) -> Vec<Complex32> {
    let mut out = vec![Complex32::new(0.0, 0.0); n];
    for (dst, &v) in out.iter_mut().zip(signal) {
        dst.re = v;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Noise(u64);

    impl Noise {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32
        }
    }

    /// Plays `probe` through a coloured acoustic path with an echo, adds noise, and records at
    /// `mic_rate`, with the sequence heard `latency` seconds after `offset`.
    fn record(spec: ProbeSpec, mic_rate: u32, offset: f64, latency: f64, noise: f32) -> Vec<f32> {
        let mic = Probe::new(spec, mic_rate);
        let rate = f64::from(mic_rate);
        let frames = ((offset + latency + spec.total_seconds() + 0.2) * rate) as usize;
        let delay = ((offset + latency) * rate).round() as usize;
        let echo = (0.008 * rate) as usize;
        let mut dry = vec![0.0_f32; frames];
        for (i, slot) in dry.iter_mut().enumerate().skip(delay) {
            *slot = mic.sample(i - delay);
        }
        let mut out = vec![0.0_f32; frames];
        let mut lp = 0.0_f32;
        let mut rng = Noise(0x2545_F491_4F6C_DD1D);
        for i in 0..frames {
            let wet = dry[i] + if i >= echo { 0.4 * dry[i - echo] } else { 0.0 };
            lp += 0.35 * (wet - lp);
            out[i] = 0.3 * lp + noise * rng.next();
        }
        out
    }

    #[test]
    fn probe_layout() {
        let spec = ProbeSpec::default();
        let probe = Probe::new(spec, 48_000);
        assert_eq!(probe.sweep().len(), 16_800);
        assert_eq!(probe.sample(0), 0.0);
        let first = (spec.lead_in * 48_000.0) as usize;
        assert_eq!(probe.sample(first), probe.sweep()[0]);
        assert!(probe
            .sweep()
            .iter()
            .all(|v| v.abs() <= spec.amplitude as f32 + 1e-6));
        assert!(probe.total_frames() > (spec.burst_offset(2) * 48_000.0) as usize);
    }

    #[test]
    fn finds_bluetooth_latency_through_a_coloured_path() {
        let spec = ProbeSpec::default();
        let recording = record(spec, 48_000, 0.12, 0.2137, 0.05);
        let estimator = LatencyEstimator::new(spec, 48_000);
        let est = estimator.estimate(&recording, 0.12).unwrap();
        assert!(
            (est.latency - 0.2137).abs() < 0.0002,
            "latency {}",
            est.latency
        );
        assert!(est.spread < 0.0002);
        assert!(est.accepted(), "confidence {}", est.confidence);
        assert_eq!(est.bursts.len(), 3);
    }

    #[test]
    fn finds_wired_latency() {
        let spec = ProbeSpec::default();
        let recording = record(spec, 44_100, 0.05, 0.0031, 0.02);
        let estimator = LatencyEstimator::new(spec, 44_100);
        let est = estimator.estimate(&recording, 0.05).unwrap();
        assert!(
            (est.latency - 0.0031).abs() < 0.0002,
            "latency {}",
            est.latency
        );
        assert!(est.accepted());
    }

    #[test]
    fn rejects_a_recording_without_the_probe() {
        let spec = ProbeSpec::default();
        let mut rng = Noise(7);
        let recording: Vec<f32> = (0..(4.0 * 48_000.0) as usize)
            .map(|_| 0.2 * rng.next())
            .collect();
        let estimator = LatencyEstimator::new(spec, 48_000);
        let est = estimator.estimate(&recording, 0.1).unwrap();
        assert!(!est.accepted(), "confidence {}", est.confidence);
    }

    #[test]
    fn short_recording_yields_nothing() {
        let estimator = LatencyEstimator::new(ProbeSpec::default(), 48_000);
        assert!(estimator.estimate(&[0.0; 100], 0.0).is_none());
    }
}
