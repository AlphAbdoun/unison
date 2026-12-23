//! Commands invoked from the interface.

// Tauri passes managed state and arguments by value; the command macro requires that signature.
#![allow(clippy::needless_pass_by_value)]

use crate::AppState;
use serde::{Deserialize, Serialize};
use tauri::State;
use unison_engine::{
    BackendInfo, CalibrationResult, DeviceId, DeviceInfo, EngineSettings, EngineStatus,
    SourceSelection,
};

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("{0}")]
    Engine(#[from] unison_engine::EngineError),
    #[error("could not save settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Join(String),
}

impl Serialize for CommandError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

type CommandResult<T> = Result<T, CommandError>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    backend: BackendInfo,
    settings: EngineSettings,
    devices: Vec<DeviceInfo>,
    status: EngineStatus,
}

/// Partial update of one output's settings. Absent fields are left unchanged.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SinkPatch {
    enabled: Option<bool>,
    gain_db: Option<f32>,
    muted: Option<bool>,
    trim_ms: Option<f64>,
    #[serde(default)]
    clear_calibration: bool,
}

fn commit(
    state: &AppState,
    change: impl FnOnce(&mut EngineSettings),
) -> CommandResult<EngineSettings> {
    let settings = state.store.lock().update(change)?;
    state.engine.apply(settings.clone());
    Ok(settings)
}

#[tauri::command]
pub fn snapshot(state: State<'_, AppState>) -> Snapshot {
    Snapshot {
        backend: state.engine.backend_info(),
        settings: state.store.lock().get().clone(),
        devices: state.engine.devices(),
        status: state.engine.status(),
    }
}

#[tauri::command]
pub fn set_running(state: State<'_, AppState>, running: bool) -> CommandResult<EngineSettings> {
    commit(&state, |s| s.running = running)
}

#[tauri::command]
pub fn set_source(
    state: State<'_, AppState>,
    source: SourceSelection,
) -> CommandResult<EngineSettings> {
    commit(&state, |s| {
        if let SourceSelection::Device { id } = &source {
            if let Some(sink) = s.sinks.get_mut(id) {
                sink.enabled = false;
            }
        }
        s.source = source;
    })
}

#[tauri::command]
pub fn update_sink(
    state: State<'_, AppState>,
    id: DeviceId,
    patch: SinkPatch,
) -> CommandResult<EngineSettings> {
    commit(&state, |s| {
        let sink = s.sinks.entry(id).or_default();
        if let Some(enabled) = patch.enabled {
            sink.enabled = enabled;
        }
        if let Some(gain) = patch.gain_db {
            sink.gain_db = gain.clamp(-60.0, 6.0);
        }
        if let Some(muted) = patch.muted {
            sink.muted = muted;
        }
        if let Some(trim) = patch.trim_ms {
            sink.trim_ms = trim.clamp(-250.0, 250.0);
        }
        if patch.clear_calibration {
            sink.calibrated_ms = None;
            sink.calibration_confidence = None;
        }
    })
}

#[tauri::command]
pub fn set_microphone(
    state: State<'_, AppState>,
    id: Option<DeviceId>,
) -> CommandResult<EngineSettings> {
    commit(&state, |s| s.microphone = id)
}

#[tauri::command]
pub fn set_margin(state: State<'_, AppState>, margin_ms: f64) -> CommandResult<EngineSettings> {
    commit(&state, |s| s.margin_ms = margin_ms.clamp(0.0, 100.0))
}

#[tauri::command]
pub fn refresh_devices(state: State<'_, AppState>) {
    state.engine.refresh_devices();
}

/// Measures one output with the microphone and stores the result when it can be trusted.
#[tauri::command]
pub async fn calibrate(
    state: State<'_, AppState>,
    id: DeviceId,
) -> CommandResult<CalibrationResult> {
    let engine = std::sync::Arc::clone(&state.engine);
    let microphone = state.store.lock().get().microphone.clone();
    let target = id.clone();
    let result = tauri::async_runtime::spawn_blocking(move || engine.calibrate(target, microphone))
        .await
        .map_err(|e| CommandError::Join(e.to_string()))??;

    if result.accepted {
        commit(&state, |s| {
            let sink = s.sinks.entry(id).or_default();
            sink.calibrated_ms = Some(result.external_ms);
            sink.calibration_confidence = Some(result.confidence);
        })?;
    }
    Ok(result)
}
