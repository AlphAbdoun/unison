//! Sink thread: pulls the bus from its ring, holds the planned delay and feeds one device.

use crate::backend::{AudioBackend, RenderStream, ThreadRole};
use crate::capture::{BUS_CHANNELS, IDLE_LAG_PERIODS};
use crate::model::{SinkState, StreamFormat};
use crate::shared::{SinkShared, SourceShared};
use rtrb::Consumer;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use unison_dsp::{
    Adjustment, ChannelMap, ControllerConfig, DelayController, Meter, Quality, Resampler,
    SmoothedGain,
};

/// Longest delay a ring can hold, in seconds. Bounds the common latency.
pub const RING_SECONDS: f64 = 1.5;

/// Extra delay kept above the theoretical minimum to absorb scheduling jitter, in seconds.
const JITTER_MARGIN: f64 = 0.006;

/// A device that accepts no data for this long is reported as stalled, in seconds.
const STALL_AFTER: f64 = 0.5;

const GAIN_RAMP_SECONDS: f32 = 0.015;

pub struct SinkContext {
    pub backend: Arc<dyn AudioBackend>,
    pub shared: Arc<SinkShared>,
    pub source: Arc<SourceShared>,
    pub source_format: StreamFormat,
    pub source_period: f64,
    pub consumer: Consumer<f32>,
}

pub fn run(ctx: SinkContext) {
    let shared = Arc::clone(&ctx.shared);
    let _scope = match ctx.backend.enter_thread(ThreadRole::Audio) {
        Ok(scope) => scope,
        Err(e) => {
            shared.fail(SinkState::Failed, e.message);
            return;
        }
    };
    let id = shared.id.clone();
    let stream = match ctx.backend.open_render(&id) {
        Ok(stream) => stream,
        Err(e) if e.is_invalidated() => {
            shared.fail(SinkState::Disconnected, e.message);
            return;
        }
        Err(e) => {
            shared.fail(SinkState::Failed, e.message);
            return;
        }
    };

    let mut pipeline = Pipeline::new(ctx, stream);
    if let Err(e) = pipeline.run() {
        let state = if e.is_invalidated() {
            SinkState::Disconnected
        } else {
            SinkState::Failed
        };
        shared.fail(state, e.message);
    }
}

struct Pipeline {
    ctx: SinkContext,
    stream: Box<dyn RenderStream>,
    source_rate: f64,
    device_rate: f64,
    device_channels: usize,
    resampler: Resampler,
    map: ChannelMap,
    gain: SmoothedGain,
    meter: Meter,
    controller: DelayController,
    input: Vec<f32>,
    bus: Vec<f32>,
    device: Vec<f32>,
    silence_debt: usize,
    skip_debt: usize,
}

impl Pipeline {
    fn new(ctx: SinkContext, stream: Box<dyn RenderStream>) -> Self {
        let format = stream.format();
        let source_rate = ctx.source_format.sample_rate;
        let buffer = stream.buffer_frames();
        let ring_frames = (RING_SECONDS * f64::from(source_rate)) as usize;
        let ratio = f64::from(source_rate) / f64::from(format.sample_rate);
        let block_in = (buffer as f64 * ratio * 1.1) as usize + 128;

        *ctx.shared.format.lock() = Some(format);
        let gain = ctx.shared.gain.load() as f32;

        Self {
            source_rate: f64::from(source_rate),
            device_rate: f64::from(format.sample_rate),
            device_channels: usize::from(format.channels),
            resampler: Resampler::new(
                BUS_CHANNELS,
                source_rate,
                format.sample_rate,
                Quality::High,
                ring_frames + block_in,
            ),
            map: ChannelMap::new(BUS_CHANNELS, usize::from(format.channels)),
            gain: SmoothedGain::new(format.sample_rate, GAIN_RAMP_SECONDS, gain),
            meter: Meter::default(),
            controller: DelayController::new(ControllerConfig::default(), source_rate),
            input: vec![0.0; block_in * BUS_CHANNELS],
            bus: vec![0.0; buffer * BUS_CHANNELS],
            device: vec![0.0; buffer * usize::from(format.channels)],
            silence_debt: 0,
            skip_debt: 0,
            stream,
            ctx,
        }
    }

    fn min_pipeline(&self) -> f64 {
        let device_buffer = self.stream.buffer_frames() as f64 / self.device_rate;
        let resampler = 33.0 / self.source_rate;
        let capture = (IDLE_LAG_PERIODS + 1.0) * self.ctx.source_period;
        device_buffer + self.stream.latency() + capture + resampler + JITTER_MARGIN
    }

    fn run(&mut self) -> crate::error::BackendResult<()> {
        let shared = Arc::clone(&self.ctx.shared);
        shared.min_pipeline.store(self.min_pipeline());

        let buffer = self.stream.buffer_frames();
        let prime = vec![0.0; buffer * self.device_channels];
        self.stream.write(&prime)?;
        self.stream.start()?;

        let wait = Duration::from_secs_f64((self.stream.period() * 4.0).clamp(0.02, 0.2));
        let mut last_update = self.ctx.backend.now();
        let mut last_progress = last_update;

        while !shared.should_stop() {
            let signalled = self.stream.wait(wait)?;
            let now = self.ctx.backend.now();
            let padding = self.stream.padding()?;
            let writable = buffer.saturating_sub(padding);

            if !signalled || writable == 0 {
                if now - last_progress > STALL_AFTER {
                    shared.set_state(SinkState::Stalled);
                }
                continue;
            }
            last_progress = now;

            let dt = (now - last_update).max(1e-4);
            last_update = now;
            self.regulate(now, padding, dt);
            self.render(writable)?;
        }
        Ok(())
    }

    /// Measures the pipeline delay of the next frame to be written and acts on the error.
    fn regulate(&mut self, now: f64, padding: usize, dt: f64) {
        let shared = Arc::clone(&self.ctx.shared);
        let consumer = &self.ctx.consumer;
        let Some((queued, end_time)) = self.ctx.source.clock.read(|| consumer.slots()) else {
            return;
        };

        let ring = (now - end_time) + (queued / BUS_CHANNELS) as f64 / self.source_rate;
        let held = (self.resampler.buffered_input_frames() + self.silence_debt as f64
            - self.skip_debt as f64)
            / self.source_rate;
        let device = padding as f64 / self.device_rate + self.stream.latency();
        let measured = ring + held + device;
        shared.measured.store(measured);

        match self.controller.update(measured, shared.target.load(), dt) {
            Adjustment::Track { speed } => {
                self.resampler.set_speed(speed);
                if shared.state() == SinkState::Starting || shared.state() == SinkState::Stalled {
                    shared.set_state(SinkState::Streaming);
                }
            }
            Adjustment::Resync { frames } => {
                if frames > 0 {
                    self.silence_debt += frames as usize;
                } else {
                    self.drop_frames((-frames) as usize);
                }
                self.gain.restart_from_silence();
                shared.resyncs.fetch_add(1, Ordering::Relaxed);
            }
        }
        shared.drift_ppm.store(self.controller.drift_ppm());
    }

    fn drop_frames(&mut self, frames: usize) {
        let from_debt = frames.min(self.silence_debt);
        self.silence_debt -= from_debt;
        self.skip_debt += frames - from_debt;
        self.settle_skip_debt();
    }

    /// Discards ring frames that were already replaced by silence or dropped on purpose.
    fn settle_skip_debt(&mut self) {
        let frames = self.skip_debt.min(self.ctx.consumer.slots() / BUS_CHANNELS);
        if frames == 0 {
            return;
        }
        if let Ok(chunk) = self.ctx.consumer.read_chunk(frames * BUS_CHANNELS) {
            chunk.commit_all();
            self.skip_debt -= frames;
        }
    }

    fn render(&mut self, writable: usize) -> crate::error::BackendResult<()> {
        self.settle_skip_debt();
        let needed = self.resampler.input_frames_needed(writable);
        let from_debt = needed.min(self.silence_debt);
        if from_debt > 0 {
            self.resampler.push_silence(from_debt);
            self.silence_debt -= from_debt;
        }

        let wanted = (needed - from_debt) * BUS_CHANNELS;
        let available = self.ctx.consumer.slots().min(wanted);
        if available > 0 {
            if let Ok(chunk) = self.ctx.consumer.read_chunk(available) {
                let (first, second) = chunk.as_slices();
                self.input[..first.len()].copy_from_slice(first);
                self.input[first.len()..first.len() + second.len()].copy_from_slice(second);
                chunk.commit_all();
                self.resampler.push(&self.input[..available]);
            }
        }
        if available < wanted {
            let missing = (wanted - available) / BUS_CHANNELS;
            self.resampler.push_silence(missing);
            self.skip_debt += missing;
            if self.ctx.shared.state() == SinkState::Streaming {
                self.ctx.shared.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }

        let bus = &mut self.bus[..writable * BUS_CHANNELS];
        let produced = self.resampler.pull(bus);
        bus[produced * BUS_CHANNELS..].fill(0.0);

        self.gain.set_target(self.ctx.shared.gain.load() as f32);
        self.gain.apply(bus, BUS_CHANNELS);
        self.meter.process(bus);
        let reading = self.meter.take();
        self.ctx.shared.peak[0].raise(reading.peak[0]);
        self.ctx.shared.peak[1].raise(reading.peak[1]);

        let device = &mut self.device[..writable * self.device_channels];
        self.map.apply(bus, device);
        self.stream.write(device)
    }
}
