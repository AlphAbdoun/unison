use crate::model::DeviceId;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendErrorKind {
    /// The endpoint was removed, disabled or reconfigured while in use.
    DeviceInvalidated,
    DeviceNotFound,
    /// Another application holds the device exclusively.
    DeviceBusy,
    Unsupported,
    Other,
}

#[derive(Debug, Clone, Error)]
#[error("{message}")]
pub struct BackendError {
    pub kind: BackendErrorKind,
    pub message: String,
}

impl BackendError {
    pub fn new(kind: BackendErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn invalidated(message: impl Into<String>) -> Self {
        Self::new(BackendErrorKind::DeviceInvalidated, message)
    }

    pub fn not_found(id: &DeviceId) -> Self {
        Self::new(
            BackendErrorKind::DeviceNotFound,
            format!("device {id} is not available"),
        )
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(BackendErrorKind::Other, message)
    }

    pub const fn is_invalidated(&self) -> bool {
        matches!(
            self.kind,
            BackendErrorKind::DeviceInvalidated | BackendErrorKind::DeviceNotFound
        )
    }
}

pub type BackendResult<T> = Result<T, BackendError>;

#[derive(Debug, Clone, Error)]
pub enum EngineError {
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error("the engine has shut down")]
    ShutDown,
    #[error("calibration is already running")]
    CalibrationBusy,
    #[error("{0}")]
    Calibration(String),
}

pub type EngineResult<T> = Result<T, EngineError>;
