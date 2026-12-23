//! Settings persistence: one JSON file in the app's config directory, written atomically.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use unison_engine::EngineSettings;

const FILE_NAME: &str = "settings.json";

#[derive(Debug)]
pub struct SettingsStore {
    path: PathBuf,
    settings: EngineSettings,
}

impl SettingsStore {
    /// Loads settings from `dir`, falling back to defaults when the file is missing or unreadable.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE_NAME);
        let settings = fs::read_to_string(&path)
            .ok()
            .and_then(|text| match serde_json::from_str(&text) {
                Ok(settings) => Some(settings),
                Err(e) => {
                    tracing::warn!("ignoring unreadable settings at {}: {e}", path.display());
                    None
                }
            })
            .unwrap_or_default();
        Self { path, settings }
    }

    pub const fn get(&self) -> &EngineSettings {
        &self.settings
    }

    /// Applies `change`, saves, and returns the new settings.
    pub fn update(
        &mut self,
        change: impl FnOnce(&mut EngineSettings),
    ) -> std::io::Result<EngineSettings> {
        let mut next = self.settings.clone();
        change(&mut next);
        self.write(&next)?;
        self.settings = next;
        Ok(self.settings.clone())
    }

    fn write(&self, settings: &EngineSettings) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
        let temp = self.path.with_extension("json.tmp");
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unison_engine::{DeviceId, SinkSettings};

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SettingsStore::load(dir.path());
        assert_eq!(store.get(), &EngineSettings::default());

        store
            .update(|s| {
                s.running = true;
                s.sinks.insert(
                    DeviceId::new("bt"),
                    SinkSettings {
                        enabled: true,
                        calibrated_ms: Some(212.5),
                        ..SinkSettings::default()
                    },
                );
            })
            .unwrap();

        let reloaded = SettingsStore::load(dir.path());
        assert!(reloaded.get().running);
        assert_eq!(
            reloaded.get().sinks[&DeviceId::new("bt")].calibrated_ms,
            Some(212.5)
        );
    }

    #[test]
    fn corrupt_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "{ not json").unwrap();
        let store = SettingsStore::load(dir.path());
        assert_eq!(store.get(), &EngineSettings::default());
    }

    #[test]
    fn missing_fields_take_defaults() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), r#"{ "running": true }"#).unwrap();
        let store = SettingsStore::load(dir.path());
        assert!(store.get().running);
        assert!((store.get().margin_ms - 10.0).abs() < f64::EPSILON);
    }
}
