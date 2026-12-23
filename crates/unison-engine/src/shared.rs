//! State shared between the supervisor and the audio threads.
//!
//! Audio threads only touch atomics here. The few mutex-guarded fields are written once at
//! start-up or on failure, never in the steady-state loop.

use crate::clock::{AtomicF64, CaptureClock, PeakCell};
use crate::model::{DeviceId, SinkState, SourceState, StreamFormat};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

#[derive(Debug)]
pub struct SinkShared {
    pub id: DeviceId,
    pub stop: AtomicBool,
    /// Pipeline delay to hold, in seconds, set by the supervisor.
    pub target: AtomicF64,
    /// Linear gain including mute, set by the supervisor.
    pub gain: AtomicF64,
    state: AtomicU8,
    pub measured: AtomicF64,
    pub min_pipeline: AtomicF64,
    pub drift_ppm: AtomicF64,
    pub underruns: AtomicU32,
    pub resyncs: AtomicU32,
    pub peak: [PeakCell; 2],
    pub format: Mutex<Option<StreamFormat>>,
    pub message: Mutex<Option<String>>,
}

impl SinkShared {
    pub fn new(id: DeviceId, target: f64, gain: f64) -> Self {
        Self {
            id,
            stop: AtomicBool::new(false),
            target: AtomicF64::new(target),
            gain: AtomicF64::new(gain),
            state: AtomicU8::new(sink_state_code(SinkState::Starting)),
            measured: AtomicF64::new(0.0),
            min_pipeline: AtomicF64::new(0.0),
            drift_ppm: AtomicF64::new(0.0),
            underruns: AtomicU32::new(0),
            resyncs: AtomicU32::new(0),
            peak: [PeakCell::default(), PeakCell::default()],
            format: Mutex::new(None),
            message: Mutex::new(None),
        }
    }

    pub fn state(&self) -> SinkState {
        sink_state_from(self.state.load(Ordering::Relaxed))
    }

    pub fn set_state(&self, state: SinkState) {
        self.state.store(sink_state_code(state), Ordering::Relaxed);
    }

    pub fn fail(&self, state: SinkState, message: impl Into<String>) {
        *self.message.lock() = Some(message.into());
        self.set_state(state);
    }

    pub fn should_stop(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub struct SourceShared {
    pub stop: AtomicBool,
    state: AtomicU8,
    pub clock: CaptureClock,
    pub peak: [PeakCell; 2],
    pub overflows: AtomicU32,
    pub format: Mutex<Option<StreamFormat>>,
    pub message: Mutex<Option<String>>,
}

impl SourceShared {
    pub fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            state: AtomicU8::new(source_state_code(SourceState::Idle)),
            clock: CaptureClock::new(),
            peak: [PeakCell::default(), PeakCell::default()],
            overflows: AtomicU32::new(0),
            format: Mutex::new(None),
            message: Mutex::new(None),
        }
    }

    pub fn state(&self) -> SourceState {
        match self.state.load(Ordering::Relaxed) {
            0 => SourceState::Capturing,
            1 => SourceState::Idle,
            _ => SourceState::Lost,
        }
    }

    pub fn set_state(&self, state: SourceState) {
        self.state
            .store(source_state_code(state), Ordering::Relaxed);
    }

    pub fn should_stop(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

impl Default for SourceShared {
    fn default() -> Self {
        Self::new()
    }
}

const fn source_state_code(state: SourceState) -> u8 {
    match state {
        SourceState::Capturing => 0,
        SourceState::Idle => 1,
        SourceState::Lost => 2,
    }
}

const fn sink_state_code(state: SinkState) -> u8 {
    match state {
        SinkState::Starting => 0,
        SinkState::Streaming => 1,
        SinkState::Stalled => 2,
        SinkState::Disconnected => 3,
        SinkState::Calibrating => 4,
        SinkState::Failed => 5,
    }
}

const fn sink_state_from(code: u8) -> SinkState {
    match code {
        0 => SinkState::Starting,
        1 => SinkState::Streaming,
        2 => SinkState::Stalled,
        3 => SinkState::Disconnected,
        4 => SinkState::Calibrating,
        _ => SinkState::Failed,
    }
}
