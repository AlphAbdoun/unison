//! Unison audio engine.
//!
//! Captures what the PC plays and renders it on any number of outputs, each on its own clock,
//! with per-output delay so that every listener hears the same sample at the same instant.
//!
//! The engine is platform-neutral. [`sim::SimBackend`] simulates devices for tests and demos, and
//! on Windows [`wasapi::WasapiBackend`] drives real hardware.

#![cfg_attr(test, allow(clippy::float_cmp))]

pub mod backend;
mod calibrate;
mod capture;
pub mod clock;
mod engine;
pub mod error;
pub mod model;
mod shared;
pub mod sim;
mod sink;
#[cfg(windows)]
pub mod wasapi;

pub use backend::AudioBackend;
pub use engine::{Engine, EngineEvent, Listener};
pub use error::{BackendError, BackendErrorKind, EngineError, EngineResult};
pub use model::*;

use std::sync::Arc;

/// The backend for this platform: WASAPI on Windows unless `UNISON_BACKEND=sim`, the simulated
/// living room everywhere else.
pub fn default_backend() -> Arc<dyn AudioBackend> {
    #[cfg(windows)]
    {
        if std::env::var("UNISON_BACKEND").as_deref() != Ok("sim") {
            match wasapi::WasapiBackend::new() {
                Ok(backend) => return Arc::new(backend),
                Err(e) => tracing::error!("WASAPI unavailable, falling back to simulation: {e}"),
            }
        }
    }
    Arc::new(sim::SimBackend::demo())
}
