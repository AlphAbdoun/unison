//! Public engine API and the supervisor thread that owns every running stream.

use crate::backend::{AudioBackend, DeviceEvent, DeviceWatch, ThreadRole};
use crate::calibrate;
use crate::capture::{self, CaptureCommand, BUS_CHANNELS};
use crate::error::{EngineError, EngineResult};
use crate::model::{
    BackendInfo, CalibrationResult, DeviceId, DeviceInfo, DeviceState, EngineSettings,
    EngineStatus, Flow, SinkSettings, SinkState, SinkStatus, SourceSelection, SourceStatus,
    StreamFormat, Transport,
};
use crate::shared::{SinkShared, SourceShared};
use crate::sink::{self, SinkContext, RING_SECONDS};
use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use unison_dsp::{db_to_linear, Planner, PlannerConfig, SinkTiming};

/// How often the supervisor replans and publishes status.
const TICK: Duration = Duration::from_millis(50);

/// Delay before reopening a device that failed, so a flapping device cannot spin the CPU.
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// Planning estimate for a sink that has not reported its own minimum yet, in seconds.
const STARTING_MIN_PIPELINE: f64 = 0.04;

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Status(EngineStatus),
    Devices(Vec<DeviceInfo>),
}

pub type Listener = Arc<dyn Fn(EngineEvent) + Send + Sync>;

enum Command {
    Apply(EngineSettings),
    Device(DeviceEvent),
    Refresh,
    Calibrate {
        device: DeviceId,
        microphone: Option<DeviceId>,
        reply: Sender<EngineResult<CalibrationResult>>,
    },
    Shutdown,
}

/// The audio engine. Cheap to share behind an `Arc`; dropping it stops all audio.
pub struct Engine {
    commands: Sender<Command>,
    supervisor: Option<JoinHandle<()>>,
    status: Arc<Mutex<EngineStatus>>,
    devices: Arc<Mutex<Vec<DeviceInfo>>>,
    info: BackendInfo,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("backend", &self.info.name)
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub fn new(backend: Arc<dyn AudioBackend>, listener: Listener) -> EngineResult<Self> {
        let (commands, receiver) = unbounded();
        let status = Arc::new(Mutex::new(EngineStatus::stopped()));
        let devices = Arc::new(Mutex::new(backend.devices()?));
        let info = BackendInfo {
            name: backend.name().to_owned(),
            simulated: backend.simulated(),
        };

        let supervisor = {
            let status = Arc::clone(&status);
            let devices = Arc::clone(&devices);
            let sender = commands.clone();
            std::thread::Builder::new()
                .name("unison-supervisor".into())
                .spawn(move || {
                    let mut supervisor =
                        Supervisor::new(backend, listener, status, devices, sender);
                    supervisor.run(&receiver);
                })
                .map_err(|e| EngineError::Calibration(e.to_string()))?
        };

        Ok(Self {
            commands,
            supervisor: Some(supervisor),
            status,
            devices,
            info,
        })
    }

    /// Reconciles the running streams with `settings`. Returns immediately.
    pub fn apply(&self, settings: EngineSettings) {
        let _ = self.commands.send(Command::Apply(settings));
    }

    pub fn status(&self) -> EngineStatus {
        self.status.lock().clone()
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.devices.lock().clone()
    }

    pub fn refresh_devices(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    pub fn backend_info(&self) -> BackendInfo {
        self.info.clone()
    }

    /// Measures the latency of `device` with the microphone. Blocks for about four seconds.
    ///
    /// Playback pauses during the measurement and resumes afterwards.
    pub fn calibrate(
        &self,
        device: DeviceId,
        microphone: Option<DeviceId>,
    ) -> EngineResult<CalibrationResult> {
        let (reply, result) = bounded(1);
        self.commands
            .send(Command::Calibrate {
                device,
                microphone,
                reply,
            })
            .map_err(|_| EngineError::ShutDown)?;
        result.recv().map_err(|_| EngineError::ShutDown)?
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
    }
}

struct SinkHandle {
    shared: Arc<SinkShared>,
    thread: Option<JoinHandle<()>>,
    name: String,
    transport: Transport,
    retry_at: Option<Instant>,
}

struct Session {
    source_id: DeviceId,
    source_name: String,
    source: Arc<SourceShared>,
    source_format: StreamFormat,
    source_period: f64,
    capture: Sender<CaptureCommand>,
    capture_thread: Option<JoinHandle<()>>,
    sinks: BTreeMap<DeviceId, SinkHandle>,
}

struct Calibration {
    device: DeviceId,
    thread: JoinHandle<EngineResult<CalibrationResult>>,
    reply: Sender<EngineResult<CalibrationResult>>,
}

struct Supervisor {
    backend: Arc<dyn AudioBackend>,
    listener: Listener,
    status: Arc<Mutex<EngineStatus>>,
    devices: Arc<Mutex<Vec<DeviceInfo>>>,
    commands: Sender<Command>,
    settings: EngineSettings,
    session: Option<Session>,
    planner: Planner,
    problem: Option<String>,
    calibration: Option<Calibration>,
    session_retry_at: Option<Instant>,
    common_latency: f64,
    bottleneck: Option<DeviceId>,
}

impl Supervisor {
    fn new(
        backend: Arc<dyn AudioBackend>,
        listener: Listener,
        status: Arc<Mutex<EngineStatus>>,
        devices: Arc<Mutex<Vec<DeviceInfo>>>,
        commands: Sender<Command>,
    ) -> Self {
        Self {
            backend,
            listener,
            status,
            devices,
            commands,
            settings: EngineSettings::default(),
            session: None,
            planner: Planner::new(PlannerConfig::default()),
            problem: None,
            calibration: None,
            session_retry_at: None,
            common_latency: 0.0,
            bottleneck: None,
        }
    }

    fn run(&mut self, receiver: &Receiver<Command>) {
        let _scope = self.backend.enter_thread(ThreadRole::Control).ok();
        let _watch: Option<Box<dyn DeviceWatch>> = {
            let sender = self.commands.clone();
            self.backend
                .watch(Box::new(move |event| {
                    let _ = sender.send(Command::Device(event));
                }))
                .ok()
        };

        let mut next_tick = Instant::now() + TICK;
        loop {
            let timeout = next_tick.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(timeout) {
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Command::Apply(settings)) => {
                    let restart = settings.source != self.settings.source
                        || (settings.margin_ms - self.settings.margin_ms).abs() > f64::EPSILON;
                    self.settings = settings;
                    if restart {
                        self.planner.set_config(self.planner_config());
                    }
                    self.reconcile();
                }
                Ok(Command::Device(event)) => {
                    self.refresh_devices();
                    if event == DeviceEvent::DefaultOutputChanged
                        && self.settings.source == SourceSelection::DefaultOutput
                    {
                        self.stop_session();
                    }
                    self.reconcile();
                }
                Ok(Command::Refresh) => {
                    self.refresh_devices();
                    self.reconcile();
                }
                Ok(Command::Calibrate {
                    device,
                    microphone,
                    reply,
                }) => self.start_calibration(device, microphone, reply),
                Err(RecvTimeoutError::Timeout) => {}
            }

            if Instant::now() >= next_tick {
                next_tick = Instant::now() + TICK;
                self.tick();
            }
        }

        self.stop_session();
        if let Some(calibration) = self.calibration.take() {
            let _ = calibration.thread.join();
        }
    }

    fn planner_config(&self) -> PlannerConfig {
        PlannerConfig {
            margin: self.settings.margin_ms / 1000.0,
            max_latency: RING_SECONDS - 0.2,
            ..PlannerConfig::default()
        }
    }

    fn refresh_devices(&mut self) {
        if let Ok(list) = self.backend.devices() {
            self.devices.lock().clone_from(&list);
            (self.listener)(EngineEvent::Devices(list));
        }
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceInfo> {
        self.devices.lock().iter().find(|d| &d.id == id).cloned()
    }

    fn resolve_source(&self) -> Option<DeviceId> {
        match &self.settings.source {
            SourceSelection::DefaultOutput => self.backend.default_output().ok().flatten(),
            SourceSelection::Device { id } => Some(id.clone()),
        }
    }

    /// Brings the running streams in line with the settings.
    fn reconcile(&mut self) {
        if self.calibration.is_some() {
            return;
        }
        if !self.settings.running {
            self.stop_session();
            self.problem = None;
            return;
        }

        let Some(source_id) = self.resolve_source() else {
            self.stop_session();
            self.problem = Some(
                "There is no output to capture from. Connect an output or pick a source.".into(),
            );
            return;
        };

        if self
            .settings
            .enabled_sinks()
            .any(|(id, _)| *id == source_id)
        {
            self.stop_session();
            let name = self
                .device(&source_id)
                .map_or_else(|| source_id.to_string(), |d| d.label());
            self.problem = Some(format!(
                "{name} is the capture source, so it can't also be a listener output. Pick another source or turn this output off."
            ));
            return;
        }

        if self
            .session
            .as_ref()
            .is_some_and(|s| s.source_id != source_id)
        {
            self.stop_session();
        }

        if self.session.is_none() {
            if self.session_retry_at.is_some_and(|t| Instant::now() < t) {
                return;
            }
            match self.start_session(&source_id) {
                Ok(session) => {
                    self.session = Some(session);
                    self.session_retry_at = None;
                    self.problem = None;
                }
                Err(message) => {
                    self.problem = Some(message);
                    self.session_retry_at = Some(Instant::now() + RETRY_AFTER);
                    return;
                }
            }
        }

        self.reconcile_sinks();
    }

    fn reconcile_sinks(&mut self) {
        let wanted: BTreeMap<DeviceId, SinkSettings> = self
            .settings
            .enabled_sinks()
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();

        let Some(session) = self.session.as_mut() else {
            return;
        };

        let removed: Vec<DeviceId> = session
            .sinks
            .keys()
            .filter(|id| !wanted.contains_key(*id))
            .cloned()
            .collect();
        for id in removed {
            if let Some(handle) = session.sinks.remove(&id) {
                stop_sink(session, handle);
            }
        }

        for (id, settings) in &wanted {
            let gain = if settings.muted {
                0.0
            } else {
                f64::from(db_to_linear(settings.gain_db.clamp(-60.0, 6.0)))
            };
            let needs_start = match session.sinks.get(id) {
                None => true,
                Some(handle) => {
                    handle.shared.gain.store(gain);
                    let finished = handle.thread.as_ref().is_none_or(JoinHandle::is_finished);
                    finished && handle.retry_at.is_none_or(|t| Instant::now() >= t)
                }
            };
            if !needs_start {
                continue;
            }
            let info = self.devices.lock().iter().find(|d| &d.id == id).cloned();
            let active = info
                .as_ref()
                .is_some_and(|d| d.state == DeviceState::Active);
            let (name, transport) = info.map_or_else(
                || (id.to_string(), Transport::Unknown),
                |d| (d.label(), d.transport),
            );

            if let Some(old) = session.sinks.remove(id) {
                stop_sink(session, old);
            }
            let handle = if active {
                spawn_sink(&self.backend, session, id, gain, name, transport)
            } else {
                let shared = Arc::new(SinkShared::new(id.clone(), 0.0, gain));
                shared.fail(SinkState::Disconnected, "The device is not connected.");
                SinkHandle {
                    shared,
                    thread: None,
                    name,
                    transport,
                    retry_at: Some(Instant::now() + RETRY_AFTER),
                }
            };
            session.sinks.insert(id.clone(), handle);
        }
    }

    fn start_session(&mut self, source_id: &DeviceId) -> Result<Session, String> {
        let source = Arc::new(SourceShared::new());
        let (capture_tx, capture_rx) = unbounded();
        let (opened_tx, opened_rx) = bounded(1);
        let backend = Arc::clone(&self.backend);
        let thread = {
            let source = Arc::clone(&source);
            let id = source_id.clone();
            std::thread::Builder::new()
                .name("unison-capture".into())
                .spawn(move || capture::run(&backend, &id, &source, &capture_rx, &opened_tx))
                .map_err(|e| e.to_string())?
        };

        let name = self
            .device(source_id)
            .map_or_else(|| source_id.to_string(), |d| d.label());
        let (format, period) = match opened_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(opened)) => opened,
            Ok(Err(message)) => {
                source.stop.store(true, Ordering::Relaxed);
                let _ = thread.join();
                return Err(format!("Could not capture {name}: {message}"));
            }
            Err(_) => {
                source.stop.store(true, Ordering::Relaxed);
                return Err(format!("{name} did not start in time."));
            }
        };

        self.planner.reset();
        Ok(Session {
            source_id: source_id.clone(),
            source_name: name,
            source,
            source_format: format,
            source_period: period,
            capture: capture_tx,
            capture_thread: Some(thread),
            sinks: BTreeMap::new(),
        })
    }

    fn stop_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            let sinks = std::mem::take(&mut session.sinks);
            for (_, handle) in sinks {
                stop_sink(&session, handle);
            }
            session.source.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = session.capture_thread.take() {
                let _ = thread.join();
            }
        }
        self.common_latency = 0.0;
        self.bottleneck = None;
    }

    fn tick(&mut self) {
        self.poll_calibration();

        let lost = self.session.as_ref().is_some_and(|s| {
            s.capture_thread
                .as_ref()
                .is_some_and(JoinHandle::is_finished)
        });
        if lost {
            let message = self
                .session
                .as_ref()
                .and_then(|s| s.source.message.lock().clone())
                .unwrap_or_default();
            let name = self
                .session
                .as_ref()
                .map(|s| s.source_name.clone())
                .unwrap_or_default();
            self.stop_session();
            self.problem = Some(
                format!("Lost the capture source {name}. {message}")
                    .trim()
                    .to_owned(),
            );
            self.session_retry_at = Some(Instant::now() + RETRY_AFTER);
        }

        if self.session.is_none() && self.settings.running && self.calibration.is_none() {
            self.reconcile();
        } else if self.session.as_ref().is_some_and(|s| {
            s.sinks.values().any(|h| {
                h.thread.as_ref().is_none_or(JoinHandle::is_finished)
                    && h.retry_at.is_none_or(|t| Instant::now() >= t)
            })
        }) {
            self.mark_failed_sinks();
            self.reconcile_sinks();
        } else {
            self.mark_failed_sinks();
        }

        self.plan();
        self.publish();
    }

    fn mark_failed_sinks(&mut self) {
        let active: Vec<DeviceId> = self
            .devices
            .lock()
            .iter()
            .filter(|d| d.state == DeviceState::Active)
            .map(|d| d.id.clone())
            .collect();
        if let Some(session) = self.session.as_mut() {
            for (id, handle) in &mut session.sinks {
                let finished = handle.thread.as_ref().is_none_or(JoinHandle::is_finished);
                if finished && handle.retry_at.is_none() {
                    handle.retry_at = Some(Instant::now() + RETRY_AFTER);
                }
                if finished && !active.contains(id) {
                    handle.shared.set_state(SinkState::Disconnected);
                }
            }
        }
    }

    fn external_for(&self, id: &DeviceId, transport: Transport) -> (f64, bool) {
        match self.settings.sinks.get(id).and_then(|s| s.calibrated_ms) {
            Some(ms) => (ms / 1000.0, true),
            None => (transport.preset_external_ms() / 1000.0, false),
        }
    }

    fn plan(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let live: Vec<(&DeviceId, &SinkHandle)> = session
            .sinks
            .iter()
            .filter(|(_, h)| {
                matches!(
                    h.shared.state(),
                    SinkState::Starting | SinkState::Streaming | SinkState::Stalled
                )
            })
            .collect();

        let timings: Vec<SinkTiming> = live
            .iter()
            .map(|(id, h)| {
                let reported = h.shared.min_pipeline.load();
                let trim = self.settings.sinks.get(*id).map_or(0.0, |s| s.trim_ms) / 1000.0;
                SinkTiming {
                    min_pipeline: if reported > 0.0 {
                        reported
                    } else {
                        STARTING_MIN_PIPELINE
                    },
                    external: self.external_for(id, h.transport).0,
                    trim,
                }
            })
            .collect();

        let plan = self.planner.plan(&timings);
        for ((_, handle), target) in live.iter().zip(&plan.targets) {
            handle.shared.target.store(target.pipeline);
        }
        self.common_latency = plan.common_latency;
        self.bottleneck = plan.bottleneck.map(|i| live[i].0.clone());
    }

    fn publish(&self) {
        let calibrating = self.calibration.as_ref().map(|c| c.device.clone());
        let status = match self.session.as_ref() {
            None => EngineStatus {
                running: false,
                problem: self.problem.clone(),
                calibrating,
                ..EngineStatus::stopped()
            },
            Some(session) => {
                let sinks = session
                    .sinks
                    .iter()
                    .map(|(id, handle)| self.sink_status(id, handle))
                    .collect();
                EngineStatus {
                    running: true,
                    source: Some(SourceStatus {
                        id: session.source_id.clone(),
                        name: session.source_name.clone(),
                        state: session.source.state(),
                        format: Some(session.source_format),
                        peak: [session.source.peak[0].take(), session.source.peak[1].take()],
                    }),
                    common_latency_ms: self.common_latency * 1000.0,
                    bottleneck: self.bottleneck.clone(),
                    sinks,
                    problem: self.problem.clone(),
                    calibrating,
                }
            }
        };
        *self.status.lock() = status.clone();
        (self.listener)(EngineEvent::Status(status));
    }

    fn sink_status(&self, id: &DeviceId, handle: &SinkHandle) -> SinkStatus {
        let shared = &handle.shared;
        let (external, calibrated) = self.external_for(id, handle.transport);
        let target = shared.target.load();
        let state = shared.state();
        let streaming = matches!(state, SinkState::Streaming | SinkState::Starting);
        let trim = self.settings.sinks.get(id).map_or(0.0, |s| s.trim_ms);
        SinkStatus {
            id: id.clone(),
            name: handle.name.clone(),
            transport: handle.transport,
            state,
            message: shared.message.lock().clone(),
            format: *shared.format.lock(),
            target_ms: target * 1000.0,
            measured_ms: shared.measured.load() * 1000.0,
            min_pipeline_ms: shared.min_pipeline.load() * 1000.0,
            external_ms: external * 1000.0,
            calibrated,
            heard_ms: (target + external) * 1000.0,
            drift_ppm: shared.drift_ppm.load(),
            underruns: shared.underruns.load(Ordering::Relaxed),
            resyncs: shared.resyncs.load(Ordering::Relaxed),
            peak: [shared.peak[0].take(), shared.peak[1].take()],
            late: streaming
                && (target + external) * 1000.0 > self.common_latency * 1000.0 + trim + 1.0,
        }
    }

    fn start_calibration(
        &mut self,
        device: DeviceId,
        microphone: Option<DeviceId>,
        reply: Sender<EngineResult<CalibrationResult>>,
    ) {
        if self.calibration.is_some() {
            let _ = reply.send(Err(EngineError::CalibrationBusy));
            return;
        }
        if self.device(&device).is_none_or(|d| d.flow != Flow::Render) {
            let _ = reply.send(Err(EngineError::Calibration(
                "that output is not connected".into(),
            )));
            return;
        }
        self.stop_session();
        let backend = Arc::clone(&self.backend);
        let target = device.clone();
        let spawned = std::thread::Builder::new()
            .name("unison-calibration".into())
            .spawn(move || calibrate::run(backend.as_ref(), &target, microphone.as_ref()));
        match spawned {
            Ok(thread) => {
                self.calibration = Some(Calibration {
                    device,
                    thread,
                    reply,
                });
            }
            Err(e) => {
                let _ = reply.send(Err(EngineError::Calibration(e.to_string())));
                self.reconcile();
            }
        }
    }

    fn poll_calibration(&mut self) {
        if !self
            .calibration
            .as_ref()
            .is_some_and(|c| c.thread.is_finished())
        {
            return;
        }
        if let Some(calibration) = self.calibration.take() {
            let result = calibration.thread.join().unwrap_or_else(|_| {
                Err(EngineError::Calibration("the measurement crashed".into()))
            });
            let _ = calibration.reply.send(result);
            self.reconcile();
        }
    }
}

fn spawn_sink(
    backend: &Arc<dyn AudioBackend>,
    session: &Session,
    id: &DeviceId,
    gain: f64,
    name: String,
    transport: Transport,
) -> SinkHandle {
    let capacity =
        (RING_SECONDS * f64::from(session.source_format.sample_rate)) as usize * BUS_CHANNELS;
    let (producer, consumer) = rtrb::RingBuffer::new(capacity);
    let shared = Arc::new(SinkShared::new(id.clone(), STARTING_MIN_PIPELINE, gain));
    let _ = session.capture.send(CaptureCommand::Attach {
        id: id.clone(),
        producer,
    });

    let context = SinkContext {
        backend: Arc::clone(backend),
        shared: Arc::clone(&shared),
        source: Arc::clone(&session.source),
        source_format: session.source_format,
        source_period: session.source_period,
        consumer,
    };
    let thread = std::thread::Builder::new()
        .name(format!("unison-sink-{name}"))
        .spawn(move || sink::run(context));

    match thread {
        Ok(thread) => SinkHandle {
            shared,
            thread: Some(thread),
            name,
            transport,
            retry_at: None,
        },
        Err(e) => {
            shared.fail(SinkState::Failed, e.to_string());
            SinkHandle {
                shared,
                thread: None,
                name,
                transport,
                retry_at: Some(Instant::now() + RETRY_AFTER),
            }
        }
    }
}

fn stop_sink(session: &Session, mut handle: SinkHandle) {
    handle.shared.stop.store(true, Ordering::Relaxed);
    let _ = session.capture.send(CaptureCommand::Detach {
        id: handle.shared.id.clone(),
    });
    if let Some(thread) = handle.thread.take() {
        let _ = thread.join();
    }
}
