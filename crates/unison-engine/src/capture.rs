//! Capture thread: reads the source in loopback and fans it out to every sink's ring.

use crate::backend::{AudioBackend, Packet, ThreadRole};
use crate::model::{DeviceId, SourceState, StreamFormat};
use crate::shared::SourceShared;
use crossbeam_channel::{Receiver, Sender};
use rtrb::Producer;
use std::sync::Arc;
use std::time::Duration;
use unison_dsp::{ChannelMap, Timeline};

/// Sample rate and channel count of the engine bus delivered to sinks.
pub const BUS_CHANNELS: usize = 2;

/// Accepted timestamp jitter before the timeline pads or trims, in seconds.
const TIMELINE_TOLERANCE: f64 = 0.002;

/// While the source is idle, silence is synthesized this many periods behind real time, so a
/// packet that arrives a little late is never overlapped and trimmed.
pub const IDLE_LAG_PERIODS: f64 = 2.0;

#[derive(Debug)]
pub enum CaptureCommand {
    Attach {
        id: DeviceId,
        producer: Producer<f32>,
    },
    Detach {
        id: DeviceId,
    },
}

struct Feed {
    id: DeviceId,
    producer: Producer<f32>,
}

/// Opens the source and reports its format, then runs until stopped or the device is lost.
pub fn run(
    backend: &Arc<dyn AudioBackend>,
    source: &DeviceId,
    shared: &Arc<SourceShared>,
    commands: &Receiver<CaptureCommand>,
    opened: &Sender<Result<(StreamFormat, f64), String>>,
) {
    let _scope = match backend.enter_thread(ThreadRole::Audio) {
        Ok(scope) => scope,
        Err(e) => {
            let _ = opened.send(Err(e.message));
            return;
        }
    };

    let mut stream = match backend.open_loopback(source) {
        Ok(stream) => stream,
        Err(e) => {
            let _ = opened.send(Err(e.message));
            return;
        }
    };
    let format = stream.format();
    if let Err(e) = stream.start() {
        let _ = opened.send(Err(e.message));
        return;
    }
    *shared.format.lock() = Some(format);
    let _ = opened.send(Ok((format, stream.period())));

    let mut pump = Pump::new(format, stream.period());
    let period = stream.period();
    let wait = Duration::from_secs_f64((period * 1.5).max(0.005));

    while !shared.should_stop() {
        while let Ok(command) = commands.try_recv() {
            pump.command(command);
        }

        let result = stream.read(wait, &mut |packet| pump.packet(shared, packet));
        match result {
            Ok(true) => shared.set_state(if pump.audible {
                SourceState::Capturing
            } else {
                SourceState::Idle
            }),
            Ok(false) => {
                let until = backend.now() - IDLE_LAG_PERIODS * period;
                pump.fill_silence(shared, until);
                shared.set_state(SourceState::Idle);
            }
            Err(e) => {
                *shared.message.lock() = Some(e.message);
                shared.set_state(SourceState::Lost);
                return;
            }
        }
    }
}

struct Pump {
    feeds: Vec<Feed>,
    map: ChannelMap,
    timeline: Timeline,
    bus: Vec<f32>,
    silence: Vec<f32>,
    input_channels: usize,
    audible: bool,
}

impl Pump {
    fn new(format: StreamFormat, period: f64) -> Self {
        let block = ((period * f64::from(format.sample_rate)).ceil() as usize).max(256) * 4;
        Self {
            feeds: Vec::with_capacity(16),
            map: ChannelMap::new(usize::from(format.channels), BUS_CHANNELS),
            timeline: Timeline::new(format.sample_rate, TIMELINE_TOLERANCE),
            bus: vec![0.0; block * BUS_CHANNELS],
            silence: vec![0.0; block * BUS_CHANNELS],
            input_channels: usize::from(format.channels),
            audible: false,
        }
    }

    fn command(&mut self, command: CaptureCommand) {
        match command {
            CaptureCommand::Attach { id, producer } => {
                self.feeds.retain(|f| f.id != id);
                self.feeds.push(Feed { id, producer });
            }
            CaptureCommand::Detach { id } => self.feeds.retain(|f| f.id != id),
        }
    }

    fn packet(&mut self, shared: &SourceShared, packet: Packet<'_>) {
        let admission = self.timeline.admit(packet.time, packet.frames);
        let end_time = self.timeline.next_time().unwrap_or(packet.time);

        shared.clock.begin();
        self.write_silence(shared, admission.pad_frames);

        let skip = admission.skip_frames.min(packet.frames);
        let usable = &packet.data[skip * self.input_channels..packet.frames * self.input_channels];
        let mut peak = [0.0_f32; 2];
        for chunk in usable.chunks(self.bus.len() / BUS_CHANNELS * self.input_channels) {
            let frames = chunk.len() / self.input_channels;
            let bus = &mut self.bus[..frames * BUS_CHANNELS];
            self.map.apply(chunk, bus);
            for frame in bus.chunks_exact(BUS_CHANNELS) {
                peak[0] = peak[0].max(frame[0].abs());
                peak[1] = peak[1].max(frame[1].abs());
            }
            distribute(&mut self.feeds, bus, shared);
        }
        shared.clock.publish(end_time);

        shared.peak[0].raise(peak[0]);
        shared.peak[1].raise(peak[1]);
        self.audible = peak[0] > 1e-5 || peak[1] > 1e-5;
    }

    fn fill_silence(&mut self, shared: &SourceShared, until: f64) {
        if self.timeline.next_time().is_none() {
            self.timeline.admit(until, 0);
            shared.clock.begin();
            shared.clock.publish(until);
            return;
        }
        let frames = self.timeline.fill_until(until);
        if frames == 0 {
            return;
        }
        shared.clock.begin();
        self.write_silence(shared, frames);
        shared
            .clock
            .publish(self.timeline.next_time().unwrap_or(until));
        self.audible = false;
    }

    fn write_silence(&mut self, shared: &SourceShared, frames: usize) {
        let mut left = frames;
        let block = self.silence.len() / BUS_CHANNELS;
        while left > 0 {
            let n = left.min(block);
            distribute(&mut self.feeds, &self.silence[..n * BUS_CHANNELS], shared);
            left -= n;
        }
    }
}

/// Copies `bus` into every ring. A full ring loses this block rather than blocking capture.
fn distribute(feeds: &mut [Feed], bus: &[f32], shared: &SourceShared) {
    for feed in feeds {
        if feed.producer.slots() < bus.len() {
            shared
                .overflows
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            continue;
        }
        if let Ok(mut chunk) = feed.producer.write_chunk(bus.len()) {
            let (first, second) = chunk.as_mut_slices();
            first.copy_from_slice(&bus[..first.len()]);
            second.copy_from_slice(&bus[first.len()..]);
            chunk.commit_all();
        }
    }
}
