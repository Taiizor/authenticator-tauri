use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

use crate::models::settings::AppSettings;

/// Returns the path to the encrypted vault file: `{app_data_dir}/vault.enc`
pub fn vault_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .expect("Failed to resolve app data directory")
        .join("vault.enc")
}

/// Returns the path to the settings file: `{app_data_dir}/settings.json`
pub fn settings_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .expect("Failed to resolve app data directory")
        .join("settings.json")
}

/// Writes `bytes` to `path` atomically, creating parent directories if needed.
///
/// The temp file is flushed to disk before the rename, so neither a crash nor
/// a power loss can leave a partial or empty file behind.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create data directory: {}", e))?;
    }

    let temp_path = path.with_extension("tmp");
    let mut file = fs::File::create(&temp_path)
        .map_err(|e| format!("Failed to create '{}': {}", temp_path.display(), e))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Failed to write '{}': {}", temp_path.display(), e))?;
    drop(file);

    fs::rename(&temp_path, path)
        .map_err(|e| format!("Failed to finalize '{}': {}", path.display(), e))
}

/// Checks whether the encrypted vault file exists on disk.
///
/// An inaccessible path is an error, not "no vault": callers offer to create a
/// new vault when this returns `false`.
pub fn vault_exists(app: &AppHandle) -> Result<bool, String> {
    vault_path(app)
        .try_exists()
        .map_err(|e| format!("Failed to check for an existing vault: {}", e))
}

/// Atomically writes a raw vault blob (already encrypted) to disk.
pub fn save_vault_blob(app: &AppHandle, blob: &[u8]) -> Result<(), String> {
    write_atomic(&vault_path(app), blob)
}

/// Writes the blob of a brand-new vault, refusing to replace an existing one.
pub fn create_vault_blob(app: &AppHandle, blob: &[u8]) -> Result<(), String> {
    write_new(&vault_path(app), blob)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match path.try_exists() {
        Ok(false) => write_atomic(path, bytes),
        Ok(true) => Err("A vault already exists and will not be overwritten".to_string()),
        Err(e) => Err(format!("Failed to check for an existing vault: {}", e)),
    }
}

/// Reads the raw encrypted vault blob from disk.
pub fn read_vault_blob(app: &AppHandle) -> Result<Vec<u8>, String> {
    let path = vault_path(app);
    fs::read(&path).map_err(|e| format!("Failed to read vault file: {}", e))
}

/// Saves application settings as pretty-printed JSON.
pub fn save_settings(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;
    write_atomic(&settings_path(app), json.as_bytes())
}

/// Loads application settings from the JSON file.
///
/// Falls back to `AppSettings::default()` if the file is missing or unreadable:
/// broken preferences must never keep the user away from their vault.
pub fn load_settings(app: &AppHandle) -> AppSettings {
    read_settings(&settings_path(app))
}

fn read_settings(path: &Path) -> AppSettings {
    let json = match fs::read_to_string(path) {
        Ok(json) => json,
        Err(e) => {
            if e.kind() != ErrorKind::NotFound {
                eprintln!("Failed to read settings file, using defaults: {}", e);
            }
            return AppSettings::default();
        }
    };

    serde_json::from_str(&json).unwrap_or_else(|e| {
        eprintln!("Invalid settings file, using defaults: {}", e);
        AppSettings::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique directory that is removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("authenticator-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn new_vault_never_replaces_an_existing_one() {
        let dir = TempDir::new();
        let path = dir.0.join("vault.enc");

        write_new(&path, b"original").unwrap();
        assert!(write_new(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn atomic_write_replaces_content_and_leaves_no_temp_file() {
        let dir = TempDir::new();
        let path = dir.0.join("nested").join("vault.enc");

        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn broken_settings_fall_back_to_defaults() {
        let dir = TempDir::new();
        let path = dir.0.join("settings.json");
        let default_lock = AppSettings::default().auto_lock_minutes;

        assert_eq!(read_settings(&path).auto_lock_minutes, default_lock);
        for broken in ["", "{ not json", r#"{"theme":"neon"}"#] {
            fs::write(&path, broken).unwrap();
            assert_eq!(read_settings(&path).auto_lock_minutes, default_lock);
        }
        fs::write(&path, r#"{"auto_lock_minutes":15}"#).unwrap();
        assert_eq!(read_settings(&path).auto_lock_minutes, 15);
    }
}
