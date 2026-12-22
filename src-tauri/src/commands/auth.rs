use std::sync::Mutex;

use rand::Rng;
use tauri::{AppHandle, State};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::keychain;
use crate::crypto::vault::{
    decrypt_vault_with_key, derive_key, encrypt_vault_with_key, extract_salt,
};
use crate::state::AppState;
use crate::storage::vault;

const SALT_LEN: usize = 16;

#[tauri::command]
pub fn is_vault_setup(app: AppHandle) -> Result<bool, String> {
    vault::vault_exists(&app)
}

#[tauri::command]
pub async fn setup_vault(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    password: String,
) -> Result<(), String> {
    let password = Zeroizing::new(password);

    // Generate a fresh salt and derive the vault key once.
    let mut salt = [0u8; SALT_LEN];
    rand::rng().fill_bytes(&mut salt);
    let key = derive_key(&password, &salt)?;

    // Persist an empty vault encrypted with the new key.
    let blob = encrypt_vault_with_key(&[], &key, &salt)?;
    vault::create_vault_blob(&app, &blob)?;

    let mut s = state.lock().map_err(|_| "State lock failed".to_string())?;
    s.accounts = Vec::new();
    s.vault_key = Some(key);
    s.vault_salt = Some(salt);
    s.unlocked = true;

    Ok(())
}

#[tauri::command]
pub async fn unlock_vault(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    password: String,
) -> Result<bool, String> {
    let password = Zeroizing::new(password);

    let blob = vault::read_vault_blob(&app)?;
    let salt = extract_salt(&blob)?;
    let key = derive_key(&password, &salt)?;

    let loaded = match decrypt_vault_with_key(&blob, &key) {
        Ok(accounts) => accounts,
        Err(_) => {
            // Wrong password — zero out the bogus key and bail.
            let mut k = key;
            k.zeroize();
            return Ok(false);
        }
    };

    let mut s = state.lock().map_err(|_| "State lock failed".to_string())?;
    s.accounts = loaded;
    s.vault_key = Some(key);
    s.vault_salt = Some(salt);
    s.unlocked = true;
    drop(s);

    if vault::load_settings(&app).remember_password {
        let _ = keychain::store_vault_key(&key);
    }

    Ok(true)
}

#[tauri::command]
pub fn lock_vault(state: State<'_, Mutex<AppState>>) -> Result<(), String> {
    let mut s = state.lock().map_err(|_| "State lock failed".to_string())?;

    // Zeroize sensitive in-memory material before dropping it.
    for account in &mut s.accounts {
        account.secret.zeroize();
    }
    if let Some(ref mut key) = s.vault_key {
        key.zeroize();
    }
    if let Some(ref mut salt) = s.vault_salt {
        salt.zeroize();
    }

    s.accounts.clear();
    s.vault_key = None;
    s.vault_salt = None;
    s.unlocked = false;

    Ok(())
}

#[tauri::command]
pub async fn try_stored_password(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<bool, String> {
    if !vault::load_settings(&app).remember_password {
        // Older versions left the master password behind when the option was
        // turned off. Clean up off-thread: a slow keychain must not delay startup.
        std::thread::spawn(|| {
            if let Err(e) = keychain::clear() {
                eprintln!("{}", e);
            }
        });
        return Ok(false);
    }

    let blob = match vault::read_vault_blob(&app) {
        Ok(b) => b,
        Err(_) => return Ok(false),
    };

    let salt = match extract_salt(&blob) {
        Ok(s) => s,
        Err(_) => return Ok(false),
    };
    let (key, is_legacy) = match keychain::retrieve_vault_key() {
        Ok(Some(key)) => (key, false),
        _ => match keychain::retrieve_legacy_password() {
            Ok(Some(password)) => (Zeroizing::new(derive_key(&password, &salt)?), true),
            _ => return Ok(false),
        },
    };

    let loaded = match decrypt_vault_with_key(&blob, &key) {
        Ok(accounts) => accounts,
        Err(_) => {
            // The stored credential no longer matches the vault.
            let _ = keychain::clear();
            return Ok(false);
        }
    };

    if is_legacy {
        let _ = keychain::store_vault_key(&key);
    }

    let mut s = state.lock().map_err(|_| "State lock failed".to_string())?;
    s.accounts = loaded;
    s.vault_key = Some(*key);
    s.vault_salt = Some(salt);
    s.unlocked = true;

    Ok(true)
}

#[tauri::command]
pub async fn change_password(
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
    old_password: String,
    new_password: String,
) -> Result<bool, String> {
    let old_password = Zeroizing::new(old_password);
    let new_password = Zeroizing::new(new_password);

    // Verify the old password against the on-disk blob.
    let blob = vault::read_vault_blob(&app)?;
    let old_salt = extract_salt(&blob)?;
    let old_key = derive_key(&old_password, &old_salt)?;
    if decrypt_vault_with_key(&blob, &old_key).is_err() {
        let mut k = old_key;
        k.zeroize();
        return Ok(false);
    }
    let mut old_key_zeroize = old_key;
    old_key_zeroize.zeroize();

    // Lock state, derive a fresh key under a new salt, re-encrypt, swap state.
    let mut s = state.lock().map_err(|_| "State lock failed".to_string())?;

    let mut new_salt = [0u8; SALT_LEN];
    rand::rng().fill_bytes(&mut new_salt);
    let new_key = derive_key(&new_password, &new_salt)?;

    let new_blob = s.reencrypt(&new_key, &new_salt)?;
    vault::save_vault_blob(&app, &new_blob)?;

    if let Some(ref mut k) = s.vault_key {
        k.zeroize();
    }
    if let Some(ref mut salt) = s.vault_salt {
        salt.zeroize();
    }
    s.vault_key = Some(new_key);
    s.vault_salt = Some(new_salt);
    drop(s);

    // Keep the keychain entry in sync with the user's preference.
    let _ = if vault::load_settings(&app).remember_password {
        keychain::store_vault_key(&new_key)
    } else {
        keychain::clear()
    };

    Ok(true)
}
