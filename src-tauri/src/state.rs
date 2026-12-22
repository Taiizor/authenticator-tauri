use tauri::AppHandle;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::vault::{derive_key, encrypt_vault_with_key};
use crate::models::account::Account;
use crate::storage::vault::save_vault_blob;

pub struct AppState {
    pub accounts: Vec<Account>,
    /// 32-byte AES-256 key derived once at unlock time. Held in memory until
    /// the vault is locked, so per-write encryption can skip Argon2id.
    pub vault_key: Option<[u8; 32]>,
    /// 16-byte salt that was used to derive `vault_key`. Required to keep the
    /// blob format identical across writes (and to re-derive after a lock).
    pub vault_salt: Option<[u8; 16]>,
    pub unlocked: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            vault_key: None,
            vault_salt: None,
            unlocked: false,
        }
    }
}

impl AppState {
    /// Encrypts the in-memory accounts with the cached key+salt and persists
    /// them. Returns an error if the vault is locked.
    ///
    /// This skips Argon2id entirely — the KDF only runs at unlock/setup/
    /// change_password time, so per-write cost is dominated by AES-GCM.
    pub fn persist(&self, app: &AppHandle) -> Result<(), String> {
        let key = self
            .vault_key
            .as_ref()
            .ok_or_else(|| "Vault is locked".to_string())?;
        let salt = self
            .vault_salt
            .as_ref()
            .ok_or_else(|| "Vault is locked".to_string())?;
        let blob = encrypt_vault_with_key(&self.accounts, key, salt)?;
        save_vault_blob(app, &blob)
    }

    /// Checks the master password by re-deriving the key under the cached salt
    /// and comparing it with the cached key in constant time.
    pub fn verify_password(&self, password: String) -> Result<(), String> {
        let password = Zeroizing::new(password);
        let (Some(key), Some(salt)) = (&self.vault_key, &self.vault_salt) else {
            return Err("Vault is locked".to_string());
        };

        let mut provided = derive_key(&password, salt)?;
        let diff = provided
            .iter()
            .zip(key.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        provided.zeroize();

        if diff == 0 {
            Ok(())
        } else {
            Err("Invalid password".to_string())
        }
    }

    /// Encrypts the in-memory accounts under a new key+salt.
    ///
    /// Fails if the vault is locked: locking empties `accounts`, so encrypting
    /// them then would replace the user's vault with an empty one.
    pub fn reencrypt(&self, key: &[u8; 32], salt: &[u8; 16]) -> Result<Vec<u8>, String> {
        if !self.unlocked {
            return Err("Vault is locked".to_string());
        }
        encrypt_vault_with_key(&self.accounts, key, salt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_password_accepts_only_the_master_password() {
        let mut state = AppState::default();
        assert!(state.verify_password("correct".to_string()).is_err());

        let salt = [3u8; 16];
        state.vault_key = Some(derive_key("correct", &salt).unwrap());
        state.vault_salt = Some(salt);
        assert!(state.verify_password("correct".to_string()).is_ok());
        assert!(state.verify_password("wrong".to_string()).is_err());
    }

    #[test]
    fn reencrypt_refuses_a_locked_vault() {
        let mut state = AppState::default();
        assert!(state.reencrypt(&[1; 32], &[2; 16]).is_err());

        state.unlocked = true;
        assert!(state.reencrypt(&[1; 32], &[2; 16]).is_ok());
    }
}
