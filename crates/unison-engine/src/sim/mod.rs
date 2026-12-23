//! Simulated audio backend.
//!
//! Every simulated device runs on its own clock with a configurable error in ppm, its own
//! period and buffer size, scheduling jitter and a latency outside the PC. Outputs are mixed into
//! a shared acoustic space that the simulated microphone records, so calibration can be exercised
//! end to end. The engine cannot tell this backend from WASAPI, which is what makes it a faithful
//! test bench and a demo mode on machines without Windows.

mod signal;
mod streams;

pub use signal::Program;

use crate::backend::{
    AudioBackend, CaptureStream, DeviceEvent, DeviceWatch, RenderStream, ThreadRole, ThreadScope,
};
use crate::error::{BackendError, BackendResult};
use crate::model::{DeviceId, DeviceInfo, DeviceState, Flow, FormFactor, StreamFormat, Transport};
use parking_lot::Mutex;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;
use streams::{SimCapture, SimRender};

/// Description of one simulated endpoint.
#[derive(Debug, Clone)]
pub struct SimDevice {
    pub id: DeviceId,
    pub name: String,
    pub adapter: String,
    pub flow: Flow,
    pub transport: Transport,
    pub form_factor: FormFactor,
    pub hands_free: bool,
    pub format: StreamFormat,
    pub period_frames: usize,
    pub buffer_frames: usize,
    /// Clock error relative to the host clock, in ppm.
    pub ppm: f64,
    /// Latency outside the PC, in seconds.
    pub external: f64,
    /// Latency reported by the stream, in seconds.
    pub stream_latency: f64,
    /// Wake-up jitter, in seconds.
    pub jitter: f64,
    pub present: bool,
}

impl SimDevice {
    pub fn output(id: &str, name: &str, adapter: &str, transport: Transport, rate: u32) -> Self {
        Self {
            id: DeviceId::new(id),
            name: name.into(),
            adapter: adapter.into(),
            flow: Flow::Render,
            transport,
            form_factor: FormFactor::Headphones,
            hands_free: false,
            format: StreamFormat {
                sample_rate: rate,
                channels: 2,
            },
            period_frames: (rate / 100) as usize,
            buffer_frames: (rate / 50) as usize,
            ppm: 0.0,
            external: transport.preset_external_ms() / 1000.0,
            stream_latency: 0.002,
            jitter: 0.0005,
            present: true,
        }
    }

    pub fn microphone(id: &str, name: &str, adapter: &str, rate: u32) -> Self {
        Self {
            flow: Flow::Capture,
            form_factor: FormFactor::Microphone,
            external: 0.0,
            format: StreamFormat {
                sample_rate: rate,
                channels: 1,
            },
            ..Self::output(id, name, adapter, Transport::Wired, rate)
        }
    }

    #[must_use]
    pub fn with_ppm(mut self, ppm: f64) -> Self {
        self.ppm = ppm;
        self
    }

    #[must_use]
    pub fn with_external(mut self, seconds: f64) -> Self {
        self.external = seconds;
        self
    }

    #[must_use]
    pub fn with_form_factor(mut self, form_factor: FormFactor) -> Self {
        self.form_factor = form_factor;
        self
    }

    #[must_use]
    pub fn with_channels(mut self, channels: u16) -> Self {
        self.format.channels = channels;
        self
    }

    #[must_use]
    pub fn hands_free(mut self) -> Self {
        self.hands_free = true;
        self.form_factor = FormFactor::Headset;
        self.format.channels = 1;
        self
    }

    fn info(&self, default: bool) -> DeviceInfo {
        DeviceInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            adapter: self.adapter.clone(),
            flow: self.flow,
            transport: self.transport,
            form_factor: self.form_factor,
            state: if self.present {
                DeviceState::Active
            } else {
                DeviceState::NotPresent
            },
            is_default: default,
            is_hands_free: self.hands_free,
            format: Some(self.format),
        }
    }
}

/// Audio a listener hears from one output, indexed by the host time it reaches the ear.
#[derive(Debug, Default)]
pub(crate) struct AirTrack {
    start: f64,
    rate: f64,
    first_frame: u64,
    samples: VecDeque<f32>,
    pub(crate) onsets: Vec<f64>,
    above: bool,
}

const AIR_SECONDS: f64 = 8.0;
const ONSET_THRESHOLD: f32 = 0.45;

impl AirTrack {
    fn new(start: f64, rate: f64) -> Self {
        Self {
            start,
            rate,
            ..Self::default()
        }
    }

    fn push(&mut self, frame: u64, value: f32) {
        if self.samples.is_empty() {
            self.first_frame = frame;
        }
        let expected = self.first_frame + self.samples.len() as u64;
        for _ in expected..frame {
            self.samples.push_back(0.0);
        }
        if value.abs() >= ONSET_THRESHOLD && !self.above {
            let previous = self.samples.back().copied().unwrap_or(0.0).abs();
            let fraction = f64::from((ONSET_THRESHOLD - previous) / (value.abs() - previous));
            let time = self.start + (frame as f64 - 1.0 + fraction.clamp(0.0, 1.0)) / self.rate;
            self.onsets.push(time);
        }
        self.above = value.abs() >= ONSET_THRESHOLD;
        self.samples.push_back(value);

        let keep = (AIR_SECONDS * self.rate) as usize;
        while self.samples.len() > keep {
            self.samples.pop_front();
            self.first_frame += 1;
        }
    }

    fn sample_at(&self, time: f64) -> f32 {
        let position = (time - self.start) * self.rate - self.first_frame as f64;
        if position < 0.0 {
            return 0.0;
        }
        let index = position.floor() as usize;
        let frac = (position - index as f64) as f32;
        match (self.samples.get(index), self.samples.get(index + 1)) {
            (Some(a), Some(b)) => a + frac * (b - a),
            (Some(a), None) => *a,
            _ => 0.0,
        }
    }
}

type Watcher = Arc<dyn Fn(DeviceEvent) + Send + Sync>;

pub(crate) struct World {
    epoch: Instant,
    devices: Mutex<Vec<SimDevice>>,
    default_output: Mutex<Option<DeviceId>>,
    program: Mutex<Program>,
    pub(crate) air: Mutex<BTreeMap<DeviceId, AirTrack>>,
    watchers: Mutex<Vec<(u64, Watcher)>>,
    next_watch: Mutex<u64>,
}

impl World {
    pub(crate) fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    pub(crate) fn device(&self, id: &DeviceId) -> Option<SimDevice> {
        self.devices.lock().iter().find(|d| &d.id == id).cloned()
    }

    pub(crate) fn present(&self, id: &DeviceId) -> bool {
        self.device(id).is_some_and(|d| d.present)
    }

    pub(crate) fn program(&self) -> Program {
        *self.program.lock()
    }

    pub(crate) fn open_track(&self, id: &DeviceId, start: f64, rate: f64) {
        self.air
            .lock()
            .insert(id.clone(), AirTrack::new(start, rate));
    }

    pub(crate) fn hear(&self, id: &DeviceId, frame: u64, value: f32) {
        if let Some(track) = self.air.lock().get_mut(id) {
            track.push(frame, value);
        }
    }

    pub(crate) fn listen(&self, time: f64) -> f32 {
        self.air.lock().values().map(|t| t.sample_at(time)).sum()
    }

    fn notify(&self, event: &DeviceEvent) {
        let watchers: Vec<Watcher> = self
            .watchers
            .lock()
            .iter()
            .map(|(_, w)| Arc::clone(w))
            .collect();
        for watcher in watchers {
            watcher(event.clone());
        }
    }
}

/// Simulated backend. Cloning shares the same simulated world.
#[derive(Clone)]
pub struct SimBackend {
    world: Arc<World>,
}

impl std::fmt::Debug for SimBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimBackend").finish_non_exhaustive()
    }
}

impl SimBackend {
    pub fn new(
        devices: Vec<SimDevice>,
        default_output: Option<DeviceId>,
        program: Program,
    ) -> Self {
        Self {
            world: Arc::new(World {
                epoch: Instant::now(),
                devices: Mutex::new(devices),
                default_output: Mutex::new(default_output),
                program: Mutex::new(program),
                air: Mutex::new(BTreeMap::new()),
                watchers: Mutex::new(Vec::new()),
                next_watch: Mutex::new(0),
            }),
        }
    }

    /// A living room: a virtual cable as the source, a wired jack, a USB headset, two Bluetooth
    /// headphones on different clocks, a hands-free endpoint and a laptop microphone.
    pub fn demo() -> Self {
        let cable = DeviceId::new("sim:cable");
        let devices = vec![
            SimDevice::output(
                "sim:cable",
                "CABLE Input",
                "VB-Audio Virtual Cable",
                Transport::Virtual,
                48_000,
            )
            .with_form_factor(FormFactor::Speakers),
            SimDevice::output(
                "sim:speakers",
                "Speakers",
                "Realtek(R) Audio",
                Transport::Wired,
                48_000,
            )
            .with_form_factor(FormFactor::Speakers)
            .with_ppm(4.0),
            SimDevice::output(
                "sim:jack",
                "Headphones",
                "Realtek(R) Audio",
                Transport::Wired,
                48_000,
            )
            .with_ppm(4.0)
            .with_external(0.0012),
            SimDevice::output(
                "sim:usb",
                "Headset Earphone",
                "Jabra Evolve2 65",
                Transport::Usb,
                48_000,
            )
            .with_ppm(62.0)
            .with_external(0.0085),
            SimDevice::output(
                "sim:bt-sony",
                "Headphones",
                "WH-1000XM4",
                Transport::Bluetooth,
                44_100,
            )
            .with_ppm(-38.0)
            .with_external(0.212),
            SimDevice::output(
                "sim:bt-buds",
                "Headphones",
                "Galaxy Buds2 Pro",
                Transport::Bluetooth,
                48_000,
            )
            .with_ppm(51.0)
            .with_external(0.168),
            SimDevice::output(
                "sim:bt-sony-hf",
                "Headset",
                "WH-1000XM4 Hands-Free",
                Transport::Bluetooth,
                16_000,
            )
            .hands_free()
            .with_external(0.15),
            SimDevice::microphone("sim:mic", "Microphone Array", "Realtek(R) Audio", 48_000),
        ];
        Self::new(devices, Some(cable), Program::Music)
    }

    /// Plugs a device in or pulls it out, as a user would.
    pub fn set_present(&self, id: &DeviceId, present: bool) {
        if let Some(device) = self.world.devices.lock().iter_mut().find(|d| &d.id == id) {
            device.present = present;
        }
        self.world.notify(&DeviceEvent::Changed);
    }

    pub fn set_program(&self, program: Program) {
        *self.world.program.lock() = program;
    }

    /// Host times at which a listener on `id` heard a click.
    pub fn onsets(&self, id: &DeviceId) -> Vec<f64> {
        self.world
            .air
            .lock()
            .get(id)
            .map(|t| t.onsets.clone())
            .unwrap_or_default()
    }
}

struct SimWatch {
    world: Arc<World>,
    key: u64,
}

impl DeviceWatch for SimWatch {}

impl Drop for SimWatch {
    fn drop(&mut self) {
        self.world.watchers.lock().retain(|(k, _)| *k != self.key);
    }
}

struct NoScope;

impl ThreadScope for NoScope {}

impl AudioBackend for SimBackend {
    fn name(&self) -> &'static str {
        "Simulation"
    }

    fn simulated(&self) -> bool {
        true
    }

    fn devices(&self) -> BackendResult<Vec<DeviceInfo>> {
        let default = self.world.default_output.lock().clone();
        Ok(self
            .world
            .devices
            .lock()
            .iter()
            .map(|d| {
                d.info(
                    Some(&d.id) == default.as_ref()
                        || (d.flow == Flow::Capture && d.id.as_str() == "sim:mic"),
                )
            })
            .collect())
    }

    fn default_output(&self) -> BackendResult<Option<DeviceId>> {
        Ok(self.world.default_output.lock().clone())
    }

    fn open_loopback(&self, id: &DeviceId) -> BackendResult<Box<dyn CaptureStream>> {
        let device = self.live(id, Flow::Render)?;
        Ok(Box::new(SimCapture::loopback(
            Arc::clone(&self.world),
            device,
        )))
    }

    fn open_render(&self, id: &DeviceId) -> BackendResult<Box<dyn RenderStream>> {
        let device = self.live(id, Flow::Render)?;
        Ok(Box::new(SimRender::new(Arc::clone(&self.world), device)))
    }

    fn open_input(&self, id: Option<&DeviceId>) -> BackendResult<Box<dyn CaptureStream>> {
        let device = match id {
            Some(id) => self.live(id, Flow::Capture)?,
            None => self
                .world
                .devices
                .lock()
                .iter()
                .find(|d| d.flow == Flow::Capture && d.present)
                .cloned()
                .ok_or_else(|| BackendError::other("no microphone is connected"))?,
        };
        Ok(Box::new(SimCapture::microphone(
            Arc::clone(&self.world),
            device,
        )))
    }

    fn watch(
        &self,
        notify: Box<dyn Fn(DeviceEvent) + Send + Sync>,
    ) -> BackendResult<Box<dyn DeviceWatch>> {
        let key = {
            let mut next = self.world.next_watch.lock();
            *next += 1;
            *next
        };
        self.world.watchers.lock().push((key, Arc::from(notify)));
        Ok(Box::new(SimWatch {
            world: Arc::clone(&self.world),
            key,
        }))
    }

    fn now(&self) -> f64 {
        self.world.now()
    }

    fn enter_thread(&self, _role: ThreadRole) -> BackendResult<Box<dyn ThreadScope>> {
        Ok(Box::new(NoScope))
    }
}

impl SimBackend {
    fn live(&self, id: &DeviceId, flow: Flow) -> BackendResult<SimDevice> {
        match self.world.device(id) {
            Some(device) if device.present && device.flow == flow => Ok(device),
            _ => Err(BackendError::not_found(id)),
        }
    }
}
