//! WASAPI backend for Windows.
//!
//! Every stream is shared-mode and event-driven, with `AUTOCONVERTPCM` so that the engine always
//! exchanges 32-bit float frames at the endpoint's mix rate and channel count. Timestamps come
//! from the QPC positions WASAPI attaches to each capture packet, and [`WasapiBackend::now`] reads
//! the same performance counter, so capture times and render deadlines share one clock.

// FFI out-parameters are passed as `&mut` borrows by design, the `implement` macro expands with
// `inline(always)`, and WASAPI buffers are allocated with at least frame alignment.
#![allow(
    clippy::borrow_as_ptr,
    clippy::ref_as_ptr,
    clippy::inline_always,
    clippy::cast_ptr_alignment
)]

mod com;
mod devices;
mod notify;
mod stream;

use crate::backend::{
    AudioBackend, CaptureStream, DeviceEvent, DeviceWatch, RenderStream, ThreadRole, ThreadScope,
};
use crate::error::{BackendError, BackendErrorKind, BackendResult};
use crate::model::{DeviceId, DeviceInfo};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_DEVICE_IN_USE,
    AUDCLNT_E_UNSUPPORTED_FORMAT,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`, returned when an endpoint ID no longer exists.
pub(crate) const E_NOTFOUND: windows::core::HRESULT =
    windows::core::HRESULT(0x8007_0490_u32 as i32);

/// Converts a Windows error into a backend error, keeping the distinctions the engine acts on.
pub(crate) fn map_error(error: &windows::core::Error) -> BackendError {
    let code = error.code();
    let kind = if code == AUDCLNT_E_DEVICE_INVALIDATED {
        BackendErrorKind::DeviceInvalidated
    } else if code == E_NOTFOUND {
        BackendErrorKind::DeviceNotFound
    } else if code == AUDCLNT_E_DEVICE_IN_USE {
        BackendErrorKind::DeviceBusy
    } else if code == AUDCLNT_E_UNSUPPORTED_FORMAT {
        BackendErrorKind::Unsupported
    } else {
        BackendErrorKind::Other
    };
    BackendError::new(kind, format!("{} ({:#010x})", error.message(), code.0))
}

pub(crate) trait WinResultExt<T> {
    fn backend(self) -> BackendResult<T>;
}

impl<T> WinResultExt<T> for windows::core::Result<T> {
    fn backend(self) -> BackendResult<T> {
        self.map_err(|e| map_error(&e))
    }
}

/// WASAPI backend. Holds no COM state, so it can be shared freely; each call initialises COM on
/// the calling thread as needed.
#[derive(Debug, Clone, Copy)]
pub struct WasapiBackend {
    qpc_frequency: f64,
}

impl WasapiBackend {
    pub fn new() -> BackendResult<Self> {
        let mut frequency = 0_i64;
        // SAFETY: the out pointer is valid for the duration of the call.
        unsafe { QueryPerformanceFrequency(&mut frequency) }.backend()?;
        let _scope = com::ComScope::enter(ThreadRole::Control)?;
        devices::enumerator()?;
        Ok(Self {
            qpc_frequency: frequency as f64,
        })
    }
}

impl AudioBackend for WasapiBackend {
    fn name(&self) -> &'static str {
        "WASAPI"
    }

    fn simulated(&self) -> bool {
        false
    }

    fn devices(&self) -> BackendResult<Vec<DeviceInfo>> {
        let _scope = com::ComScope::enter(ThreadRole::Control)?;
        devices::list()
    }

    fn default_output(&self) -> BackendResult<Option<DeviceId>> {
        let _scope = com::ComScope::enter(ThreadRole::Control)?;
        devices::default_endpoint(eRender, eConsole)
    }

    fn open_loopback(&self, id: &DeviceId) -> BackendResult<Box<dyn CaptureStream>> {
        let device = devices::open(id)?;
        Ok(Box::new(stream::WasapiCapture::open(&device, true)?))
    }

    fn open_render(&self, id: &DeviceId) -> BackendResult<Box<dyn RenderStream>> {
        let device = devices::open(id)?;
        Ok(Box::new(stream::WasapiRender::open(&device)?))
    }

    fn open_input(&self, id: Option<&DeviceId>) -> BackendResult<Box<dyn CaptureStream>> {
        let id = match id {
            Some(id) => id.clone(),
            None => devices::default_endpoint(eCapture, eConsole)?.ok_or_else(|| {
                BackendError::new(
                    BackendErrorKind::DeviceNotFound,
                    "no microphone is connected",
                )
            })?,
        };
        let device = devices::open(&id)?;
        Ok(Box::new(stream::WasapiCapture::open(&device, false)?))
    }

    fn watch(
        &self,
        notify: Box<dyn Fn(DeviceEvent) + Send + Sync>,
    ) -> BackendResult<Box<dyn DeviceWatch>> {
        Ok(Box::new(notify::Watch::register(notify)?))
    }

    fn now(&self) -> f64 {
        let mut counter = 0_i64;
        // SAFETY: the out pointer is valid for the duration of the call. QPC cannot fail on
        // Windows XP and later, so the result is ignored.
        let _ = unsafe { QueryPerformanceCounter(&mut counter) };
        counter as f64 / self.qpc_frequency
    }

    fn enter_thread(&self, role: ThreadRole) -> BackendResult<Box<dyn ThreadScope>> {
        Ok(Box::new(com::ComScope::enter(role)?))
    }
}
