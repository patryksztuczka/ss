//! The loaded settings and their file. `Root` owns the one instance; every
//! window reads it there, and Rune redraws them all when it changes.

use std::path::PathBuf;

use color_eyre::eyre::Result;

use super::{Settings, SettingsPatch};

pub struct SettingsModel {
    path: PathBuf,
    settings: Settings,
}

impl SettingsModel {
    /// Loads settings, persisting shortcut repairs.
    pub fn load(path: PathBuf) -> Self {
        let settings = super::load(&path);
        Self { path, settings }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Applies the patch, then writes the file. The new value stays even if
    /// the write fails, as in the Electron store.
    pub fn update(&mut self, patch: SettingsPatch) -> Result<()> {
        self.settings.apply(patch);
        super::save(&self.path, &self.settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AfterCapture;

    #[test]
    fn update_changes_the_settings_and_persists() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let mut model = SettingsModel::load(path.clone());

        model
            .update(SettingsPatch {
                after_capture: Some(AfterCapture::Editor),
                ..SettingsPatch::default()
            })
            .unwrap();

        assert_eq!(model.settings().after_capture, AfterCapture::Editor);
        assert_eq!(
            crate::settings::read(&path).settings.after_capture,
            AfterCapture::Editor
        );
    }

    #[test]
    fn a_failed_write_keeps_the_new_value() {
        let directory = tempfile::tempdir().unwrap();
        // The parent is a file, so the atomic save cannot create its temp file.
        let blocker = directory.path().join("blocker");
        std::fs::write(&blocker, b"").unwrap();
        let mut model = SettingsModel::load(blocker.join("settings.json"));

        let result = model.update(SettingsPatch {
            after_capture: Some(AfterCapture::Nothing),
            ..SettingsPatch::default()
        });

        assert!(result.is_err());
        assert_eq!(model.settings().after_capture, AfterCapture::Nothing);
    }
}
