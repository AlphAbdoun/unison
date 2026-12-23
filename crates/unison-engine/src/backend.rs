//! Abstraction over the platform audio API.
//!
//! Streams are opened on the thread that uses them and never cross threads, which matches the
//! COM threading rules on Windows. The backend itself is shared.

use crate::error::BackendResult;
use crate::model::{DeviceId, DeviceInfo, StreamFormat};
use std::fmt;
use std::time::Duration;

/// One block of captured audio.
#[derive(Debug, Clone, Copy)]
pub struct Packet<'a> {
    /// Interleaved samples in the stream's format.
    pub data: &'a [f32],
    pub frames: usize,
    /// Capture time of the first frame, on the backend clock, in seconds.
    pub time: f64,
}

pub trait CaptureStream {
    fn format(&self) -> StreamFormat;
    /// Device period, in seconds.
    fn period(&self) -> f64;
    fn start(&mut self) -> BackendResult<()>;
    /// Waits up to `timeout` for data and hands every available packet to `on_packet`.
    ///
    /// Returns `false` when the wait timed out with no data.
    fn read(
        &mut self,
        timeout: Duration,
        on_packet: &mut dyn FnMut(Packet<'_>),
    ) -> BackendResult<bool>;
}

pub trait RenderStream {
    fn format(&self) -> StreamFormat;
    /// Size of the device buffer, in frames.
    fn buffer_frames(&self) -> usize;
    /// Device period, in seconds.
    fn period(&self) -> f64;
    /// Latency between a frame leaving the device buffer and reaching the output, in seconds.
    fn latency(&self) -> f64;
    fn start(&mut self) -> BackendResult<()>;
    /// Waits up to `timeout` for the device to request data. Returns `false` on timeout.
    fn wait(&mut self, timeout: Duration) -> BackendResult<bool>;
    /// Frames queued in the device buffer and not yet played.
    fn padding(&mut self) -> BackendResult<usize>;
    /// Queues interleaved frames. The caller never writes more than `buffer_frames - padding`.
    fn write(&mut self, data: &[f32]) -> BackendResult<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceEvent {
    /// The set of devices or their state changed.
    Changed,
    DefaultOutputChanged,
}

/// Keeps a device watch registered until dropped.
pub trait DeviceWatch: Send {}

/// Per-thread setup the platform needs, such as COM initialisation and real-time scheduling.
pub trait ThreadScope {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRole {
    /// Real-time audio thread.
    Audio,
    /// Control thread that only opens devices and reads properties.
    Control,
}

pub trait AudioBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn simulated(&self) -> bool;
    fn devices(&self) -> BackendResult<Vec<DeviceInfo>>;
    fn default_output(&self) -> BackendResult<Option<DeviceId>>;
    fn open_loopback(&self, id: &DeviceId) -> BackendResult<Box<dyn CaptureStream>>;
    fn open_render(&self, id: &DeviceId) -> BackendResult<Box<dyn RenderStream>>;
    /// Opens a microphone, or the default input when `id` is `None`.
    fn open_input(&self, id: Option<&DeviceId>) -> BackendResult<Box<dyn CaptureStream>>;
    fn watch(
        &self,
        notify: Box<dyn Fn(DeviceEvent) + Send + Sync>,
    ) -> BackendResult<Box<dyn DeviceWatch>>;
    /// Monotonic clock shared by all stream timestamps, in seconds.
    fn now(&self) -> f64;
    fn enter_thread(&self, role: ThreadRole) -> BackendResult<Box<dyn ThreadScope>>;
}

impl fmt::Debug for dyn AudioBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioBackend")
            .field("name", &self.name())
            .finish()
    }
}
