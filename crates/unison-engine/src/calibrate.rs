//! Acoustic calibration of one output against a microphone.

use crate::backend::{AudioBackend, ThreadRole};
use crate::error::{EngineError, EngineResult};
use crate::model::{CalibrationResult, DeviceId};
use std::time::Duration;
use unison_dsp::{LatencyEstimator, Probe, ProbeSpec, Timeline};

/// Silence written before the probe so both streams are running steadily, in seconds.
const SETTLE_SECONDS: f64 = 0.25;

/// Plays the probe on `device` while recording `microphone`, and measures the latency outside
/// the PC: Bluetooth codec, radio and headset buffer for wireless outputs.
pub fn run(
    backend: &dyn AudioBackend,
    device: &DeviceId,
    microphone: Option<&DeviceId>,
) -> EngineResult<CalibrationResult> {
    let _scope = backend.enter_thread(ThreadRole::Audio)?;
    let mut render = backend.open_render(device)?;
    let mut mic = backend.open_input(microphone)?;

    let out_format = render.format();
    let mic_format = mic.format();
    let out_channels = usize::from(out_format.channels);
    let mic_channels = usize::from(mic_format.channels);
    let out_rate = f64::from(out_format.sample_rate);
    let mic_rate = f64::from(mic_format.sample_rate);

    let spec = ProbeSpec::default();
    let probe = Probe::new(spec, out_format.sample_rate);
    let estimator = LatencyEstimator::new(spec, mic_format.sample_rate);

    let buffer = render.buffer_frames();
    let settle_frames = (SETTLE_SECONDS * out_rate) as usize;
    let total_frames = settle_frames + probe.total_frames();
    let mut block = vec![0.0_f32; buffer * out_channels];

    let mut recording: Vec<f32> =
        Vec::with_capacity((spec.total_seconds() * 2.0 * mic_rate) as usize);
    let mut timeline = Timeline::new(mic_format.sample_rate, 0.002);
    let mut recording_start: Option<f64> = None;
    let mut probe_heard_at: Option<f64> = None;

    render.write(&block)?;
    mic.start()?;
    render.start()?;

    let deadline = backend.now() + spec.total_seconds() + SETTLE_SECONDS + 4.0;
    let mut written = 0_usize;

    loop {
        if backend.now() > deadline {
            return Err(EngineError::Calibration(
                "the output or the microphone stopped responding".into(),
            ));
        }

        if written < total_frames && render.wait(Duration::from_millis(5))? {
            let now = backend.now();
            let padding = render.padding()?;
            let frames = buffer.saturating_sub(padding).min(total_frames - written);
            for (i, frame) in block
                .chunks_exact_mut(out_channels)
                .take(frames)
                .enumerate()
            {
                let index = written + i;
                let value = if index >= settle_frames {
                    probe.sample(index - settle_frames)
                } else {
                    0.0
                };
                frame.fill(value);
            }
            if probe_heard_at.is_none() && written + frames > settle_frames {
                let offset = settle_frames.saturating_sub(written);
                probe_heard_at =
                    Some(now + (padding + offset) as f64 / out_rate + render.latency());
            }
            render.write(&block[..frames * out_channels])?;
            written += frames;
        } else if written >= total_frames {
            std::thread::sleep(Duration::from_millis(5));
        }

        mic.read(Duration::ZERO, &mut |packet| {
            if recording_start.is_none() {
                recording_start = Some(packet.time);
            }
            let admission = timeline.admit(packet.time, packet.frames);
            recording.extend(std::iter::repeat_n(0.0, admission.pad_frames));
            for frame in packet
                .data
                .chunks_exact(mic_channels)
                .skip(admission.skip_frames)
            {
                recording.push(frame.iter().sum::<f32>() / mic_channels as f32);
            }
        })?;

        if let (Some(start), Some(heard)) = (recording_start, probe_heard_at) {
            let recorded_until = start + recording.len() as f64 / mic_rate;
            if recorded_until >= heard + spec.total_seconds() {
                break;
            }
        }
    }

    let (Some(start), Some(heard)) = (recording_start, probe_heard_at) else {
        return Err(EngineError::Calibration(
            "no audio reached the microphone".into(),
        ));
    };
    let estimate = estimator
        .estimate(&recording, heard - start)
        .ok_or_else(|| EngineError::Calibration("the recording was too short".into()))?;

    Ok(CalibrationResult {
        device: device.clone(),
        external_ms: estimate.latency * 1000.0,
        spread_ms: estimate.spread * 1000.0,
        confidence: estimate.confidence,
        accepted: estimate.accepted() && estimate.latency > -0.005,
        bursts_ms: estimate.bursts.iter().map(|b| b * 1000.0).collect(),
    })
}
