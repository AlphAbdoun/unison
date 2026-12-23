//! Variable-ratio polyphase resampler with a Kaiser-windowed sinc kernel.
//!
//! The resampler converts between the source and sink sample rates and, at the same time, absorbs
//! clock drift: the sink's controller nudges the speed by a few hundred ppm without glitches,
//! because the kernel is evaluated at an arbitrary fractional position for every output frame.
//!
//! Streaming model: input is appended with [`Resampler::push`], output is drawn with
//! [`Resampler::pull`]. [`Resampler::input_frames_needed`] says how many input frames must be pushed
//! before a given number of output frames can be produced, which lets a sink pull an exact device
//! buffer size every period.

use std::f64::consts::PI;

/// Kernel length and phase resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// 32 taps, 128 phases. Transparent for small ratio changes around 1.0.
    Balanced,
    /// 64 taps, 256 phases. Over 90 dB of image rejection for 44.1/48 kHz conversion.
    High,
}

impl Quality {
    const fn half_taps(self) -> usize {
        match self {
            Self::Balanced => 16,
            Self::High => 32,
        }
    }

    const fn phases(self) -> usize {
        match self {
            Self::Balanced => 128,
            Self::High => 256,
        }
    }

    const fn kaiser_beta(self) -> f64 {
        match self {
            Self::Balanced => 8.0,
            Self::High => 10.0,
        }
    }
}

/// Fraction of the output Nyquist frequency kept in the passband.
const ROLLOFF: f64 = 0.94;

/// Largest speed deviation accepted from a controller, as a safety net.
const MAX_SPEED_DEVIATION: f64 = 0.05;

#[derive(Debug, Clone)]
pub struct Resampler {
    channels: usize,
    half: usize,
    phases: usize,
    taps: usize,
    table: Vec<f32>,
    scratch: Vec<f32>,
    buf: Vec<f32>,
    pos: f64,
    nominal_step: f64,
    step: f64,
}

impl Resampler {
    /// Creates a resampler from `input_rate` to `output_rate`.
    ///
    /// `max_block_frames` is the largest number of input frames that will be pending at once; the
    /// internal buffer is reserved for it so that the audio path never allocates.
    pub fn new(
        channels: usize,
        input_rate: u32,
        output_rate: u32,
        quality: Quality,
        max_block_frames: usize,
    ) -> Self {
        assert!(channels > 0, "channel count must be positive");
        assert!(
            input_rate > 0 && output_rate > 0,
            "sample rates must be positive"
        );

        let half = quality.half_taps();
        let phases = quality.phases();
        let taps = 2 * half;
        let nominal_step = f64::from(input_rate) / f64::from(output_rate);
        let cutoff = (1.0 / nominal_step).min(1.0) * ROLLOFF;
        let table = build_table(half, phases, cutoff, quality.kaiser_beta());

        let mut resampler = Self {
            channels,
            half,
            phases,
            taps,
            table,
            scratch: vec![0.0; taps],
            buf: Vec::with_capacity((max_block_frames + 4 * taps) * channels),
            pos: 0.0,
            nominal_step,
            step: nominal_step,
        };
        resampler.reset();
        resampler
    }

    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Clears all history. The next output frame corresponds to the next input frame pushed.
    pub fn reset(&mut self) {
        self.buf.clear();
        self.buf.resize((self.half - 1) * self.channels, 0.0);
        self.pos = (self.half - 1) as f64;
    }

    /// Sets the consumption speed relative to the nominal rate ratio.
    ///
    /// A speed above 1.0 consumes input faster than nominal, which shrinks the delay held upstream.
    pub fn set_speed(&mut self, speed: f64) {
        let speed = speed.clamp(1.0 - MAX_SPEED_DEVIATION, 1.0 + MAX_SPEED_DEVIATION);
        self.step = self.nominal_step * speed;
    }

    pub fn speed(&self) -> f64 {
        self.step / self.nominal_step
    }

    /// Input frames held inside the resampler that have not yet produced output.
    ///
    /// This is the resampler's exact contribution to the pipeline delay, in input frames.
    pub fn buffered_input_frames(&self) -> f64 {
        self.frames_in_buf() as f64 - self.pos
    }

    /// Number of input frames to push before `output_frames` can be pulled.
    pub fn input_frames_needed(&self, output_frames: usize) -> usize {
        if output_frames == 0 {
            return 0;
        }
        let last = self.pos + (output_frames - 1) as f64 * self.step;
        let required = last.floor() as usize + self.half + 1;
        required.saturating_sub(self.frames_in_buf())
    }

    /// Appends interleaved input frames.
    pub fn push(&mut self, input: &[f32]) {
        debug_assert_eq!(input.len() % self.channels, 0);
        self.buf.extend_from_slice(input);
    }

    /// Appends `frames` frames of silence.
    pub fn push_silence(&mut self, frames: usize) {
        self.buf
            .resize(self.buf.len() + frames * self.channels, 0.0);
    }

    /// Writes as many interleaved output frames into `out` as the pending input allows.
    ///
    /// Returns the number of frames written.
    pub fn pull(&mut self, out: &mut [f32]) -> usize {
        let ch = self.channels;
        let capacity = out.len() / ch;
        let available = self.frames_in_buf();
        let mut written = 0;

        while written < capacity {
            let base = self.pos.floor();
            let index = base as usize;
            if index + self.half >= available {
                break;
            }
            self.load_kernel(self.pos - base);
            let start = (index + 1 - self.half) * ch;
            let frame = &mut out[written * ch..(written + 1) * ch];
            frame.fill(0.0);
            for (tap, coef) in self.scratch.iter().enumerate() {
                let offset = start + tap * ch;
                for (c, sample) in frame.iter_mut().enumerate() {
                    *sample += self.buf[offset + c] * coef;
                }
            }
            self.pos += self.step;
            written += 1;
        }

        self.compact();
        written
    }

    fn frames_in_buf(&self) -> usize {
        self.buf.len() / self.channels
    }

    fn load_kernel(&mut self, frac: f64) {
        let phase = frac * self.phases as f64;
        let row = (phase.floor() as usize).min(self.phases - 1);
        let blend = (phase - row as f64) as f32;
        let lower = &self.table[row * self.taps..(row + 1) * self.taps];
        let upper = &self.table[(row + 1) * self.taps..(row + 2) * self.taps];
        for ((dst, &a), &b) in self.scratch.iter_mut().zip(lower).zip(upper) {
            *dst = a + blend * (b - a);
        }
    }

    fn compact(&mut self) {
        let first_needed = self.pos.floor() as usize + 1;
        if first_needed > self.half {
            let drop = first_needed - self.half;
            self.buf.drain(..drop * self.channels);
            self.pos -= drop as f64;
        }
    }
}

fn build_table(half: usize, phases: usize, cutoff: f64, beta: f64) -> Vec<f32> {
    let taps = 2 * half;
    let norm = bessel_i0(beta);
    let mut table = Vec::with_capacity((phases + 1) * taps);
    let mut row = vec![0.0_f64; taps];

    for p in 0..=phases {
        let frac = p as f64 / phases as f64;
        for (j, coef) in row.iter_mut().enumerate() {
            let x = frac + (half - 1) as f64 - j as f64;
            *coef = kernel(x, half as f64, cutoff, beta, norm);
        }
        let sum: f64 = row.iter().sum();
        table.extend(row.iter().map(|&c| (c / sum) as f32));
    }
    table
}

fn kernel(x: f64, half: f64, cutoff: f64, beta: f64, norm: f64) -> f64 {
    let ratio = x / half;
    if ratio.abs() >= 1.0 {
        return 0.0;
    }
    let window = bessel_i0(beta * (1.0 - ratio * ratio).sqrt()) / norm;
    cutoff * sinc(cutoff * x) * window
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

/// Modified Bessel function of the first kind, order zero, by its power series.
fn bessel_i0(x: f64) -> f64 {
    let half_x = x / 2.0;
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..64_u32 {
        term *= half_x / f64::from(k);
        let squared = term * term;
        sum += squared;
        if squared < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: f64, freq: f64, frames: usize, channels: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for n in 0..frames {
            let v = (2.0 * PI * freq * n as f64 / rate).sin() as f32;
            for _ in 0..channels {
                out.push(v * 0.5);
            }
        }
        out
    }

    fn run(resampler: &mut Resampler, input: &[f32], block: usize) -> Vec<f32> {
        let ch = resampler.channels();
        let mut output = Vec::new();
        let mut scratch = vec![0.0; block * 4 * ch];
        for chunk in input.chunks(block * ch) {
            resampler.push(chunk);
            loop {
                let n = resampler.pull(&mut scratch);
                output.extend_from_slice(&scratch[..n * ch]);
                if n == 0 {
                    break;
                }
            }
        }
        output
    }

    fn snr_db(signal: &[f32], reference: impl Fn(usize) -> f64, skip: usize, ch: usize) -> f64 {
        let mut signal_power = 0.0;
        let mut noise_power = 0.0;
        for (frame, values) in signal.chunks(ch).enumerate().skip(skip) {
            let expected = reference(frame);
            for &v in values {
                signal_power += expected * expected;
                noise_power += (f64::from(v) - expected).powi(2);
            }
        }
        10.0 * (signal_power / noise_power).log10()
    }

    #[test]
    fn kernel_rows_have_unity_dc_gain() {
        let r = Resampler::new(1, 48_000, 44_100, Quality::High, 1024);
        for row in r.table.chunks(r.taps) {
            let sum: f32 = row.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn identity_rate_preserves_a_tone() {
        let mut r = Resampler::new(2, 48_000, 48_000, Quality::Balanced, 4096);
        let input = sine(48_000.0, 1_000.0, 48_000, 2);
        let output = run(&mut r, &input, 480);
        let reference = |n: usize| 0.5 * (2.0 * PI * 1_000.0 * n as f64 / 48_000.0).sin();
        assert!(snr_db(&output, reference, 64, 2) > 80.0);
    }

    #[test]
    fn downsampling_tone_is_clean() {
        let mut r = Resampler::new(2, 48_000, 44_100, Quality::High, 4096);
        let input = sine(48_000.0, 1_000.0, 96_000, 2);
        let output = run(&mut r, &input, 480);
        let step = 48_000.0 / 44_100.0;
        let reference = |n: usize| 0.5 * (2.0 * PI * 1_000.0 * (n as f64 * step) / 48_000.0).sin();
        assert!(snr_db(&output, reference, 128, 2) > 80.0);
    }

    #[test]
    fn upsampling_tone_is_clean() {
        let mut r = Resampler::new(1, 44_100, 48_000, Quality::High, 4096);
        let input = sine(44_100.0, 5_000.0, 88_200, 1);
        let output = run(&mut r, &input, 441);
        let step = 44_100.0 / 48_000.0;
        let reference = |n: usize| 0.5 * (2.0 * PI * 5_000.0 * (n as f64 * step) / 44_100.0).sin();
        assert!(snr_db(&output, reference, 128, 1) > 80.0);
    }

    #[test]
    fn content_above_output_nyquist_is_rejected() {
        let mut r = Resampler::new(1, 48_000, 44_100, Quality::High, 4096);
        let input = sine(48_000.0, 23_500.0, 96_000, 1);
        let output = run(&mut r, &input, 480);
        let tail = &output[4096..];
        let rms =
            (tail.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / tail.len() as f64).sqrt();
        let input_rms = 0.5 / 2.0_f64.sqrt();
        assert!(20.0 * (rms / input_rms).log10() < -60.0);
    }

    #[test]
    fn output_count_follows_rate_ratio() {
        let mut r = Resampler::new(2, 48_000, 44_100, Quality::Balanced, 4096);
        let input = vec![0.0; 480_000 * 2];
        let output = run(&mut r, &input, 480);
        let frames = output.len() / 2;
        assert!((frames as i64 - 441_000).abs() <= 40, "got {frames}");
    }

    #[test]
    fn speed_changes_consumption() {
        let mut r = Resampler::new(1, 48_000, 48_000, Quality::Balanced, 4096);
        r.set_speed(1.001);
        let input = vec![0.0; 1_000_000];
        let output = run(&mut r, &input, 1000);
        let expected = 1_000_000.0 / 1.001;
        assert!((output.len() as f64 - expected).abs() < 40.0);
    }

    #[test]
    fn needed_input_produces_exact_output() {
        let mut r = Resampler::new(2, 44_100, 48_000, Quality::High, 8192);
        let mut out = vec![0.0; 2 * 480];
        for _ in 0..200 {
            let needed = r.input_frames_needed(480);
            r.push_silence(needed);
            assert_eq!(r.pull(&mut out), 480);
            assert_eq!(r.input_frames_needed(0), 0);
        }
    }

    #[test]
    fn buffered_frames_stay_bounded() {
        let mut r = Resampler::new(2, 48_000, 44_100, Quality::High, 8192);
        let mut out = vec![0.0; 2 * 441];
        for _ in 0..1000 {
            let needed = r.input_frames_needed(441);
            r.push_silence(needed);
            r.pull(&mut out);
            let held = r.buffered_input_frames();
            assert!(held >= 0.0 && held < (2 * r.half + 2) as f64, "held {held}");
        }
    }
}
