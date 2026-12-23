//! Signal processing building blocks for Unison.
//!
//! Everything here is deterministic and free of I/O, so it can be tested exhaustively and used
//! from real-time threads. Types that run on the audio path never allocate after construction.

#![cfg_attr(test, allow(clippy::float_cmp))]

pub mod calibration;
pub mod channels;
pub mod controller;
pub mod gain;
pub mod meter;
pub mod planner;
pub mod resampler;
pub mod timeline;

pub use calibration::{Estimate, LatencyEstimator, Probe, ProbeSpec};
pub use channels::ChannelMap;
pub use controller::{Adjustment, ControllerConfig, DelayController};
pub use gain::{db_to_linear, linear_to_db, SmoothedGain};
pub use meter::{Meter, MeterReading};
pub use planner::{AlignmentPlan, Planner, PlannerConfig, SinkTarget, SinkTiming};
pub use resampler::{Quality, Resampler};
pub use timeline::{Admission, Timeline};
