//! Unison desktop shell: owns the engine, persists settings and bridges events to the interface.

mod commands;
mod settings;
mod tray;

use parking_lot::Mutex;
use settings::SettingsStore;
use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};
use unison_engine::{Engine, EngineEvent};

#[derive(Debug)]
pub struct AppState {
    pub engine: Arc<Engine>,
    pub store: Mutex<SettingsStore>,
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            let store = SettingsStore::load(&dir);

            let handle = app.handle().clone();
            let listener = Arc::new(move |event: EngineEvent| match event {
                EngineEvent::Status(status) => {
                    let _ = handle.emit("engine://status", status);
                }
                EngineEvent::Devices(devices) => {
                    let _ = handle.emit("engine://devices", devices);
                }
            });

            let engine = Arc::new(Engine::new(unison_engine::default_backend(), listener)?);
            engine.apply(store.get().clone());
            app.manage(AppState {
                engine,
                store: Mutex::new(store),
            });
            tray::install(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let running = window
                    .try_state::<AppState>()
                    .is_some_and(|state| state.store.lock().get().running);
                if running {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::set_running,
            commands::set_source,
            commands::update_sink,
            commands::set_microphone,
            commands::set_margin,
            commands::refresh_devices,
            commands::calibrate,
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Unison");
}
