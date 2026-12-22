use std::sync::Mutex;

use tauri::{AppHandle, State};
use zeroize::Zeroizing;

use crate::crypto::keychain;
use crate::models::settings::AppSettings;
use crate::state::AppState;
use crate::storage::vault;

#[tauri::command]
pub fn get_settings(app: AppHandle) -> AppSettings {
    vault::load_settings(&app)
}

#[tauri::command]
pub fn update_settings(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    // Update the keychain first: if that fails, the saved preference must not
    // claim otherwise.
    if settings.remember_password != vault::load_settings(&app).remember_password {
        if settings.remember_password {
            let key = state
                .lock()
                .map_err(|_| "State lock failed".to_string())?
                .vault_key
                .map(Zeroizing::new)
                .ok_or_else(|| "Vault is locked".to_string())?;
            keychain::store_vault_key(&key)?;
        } else {
            keychain::clear()?;
        }
    }

    vault::save_settings(&app, &settings)?;
    Ok(settings)
}

#[tauri::command]
pub fn get_categories(state: State<'_, Mutex<AppState>>) -> Result<Vec<String>, String> {
    let s = state.lock().map_err(|_| "State lock failed".to_string())?;

    if !s.unlocked {
        return Err("Vault is locked".to_string());
    }

    let mut categories: Vec<String> = s
        .accounts
        .iter()
        .filter_map(|a| a.category.clone())
        .collect();

    categories.sort();
    categories.dedup();

    Ok(categories)
}
