use base64::{engine::general_purpose::STANDARD, Engine};
use keyring::{Entry, Error};
use zeroize::Zeroizing;

const SERVICE_NAME: &str = "authenticator";
/// Holds the base64-encoded vault key.
const VAULT_KEY_ENTRY: &str = "vault-key";
/// Older versions stored the master password itself here. Only read to migrate.
const LEGACY_PASSWORD_ENTRY: &str = "master-key";

/// Initialize the default platform-native credential store. Must be called once at startup
/// before any other function in this module.
pub fn init() -> Result<(), String> {
    Ok(())
}

/// Stores the derived vault key and removes any master password left behind by
/// older versions.
///
/// The key only opens this vault and is replaced on every password change,
/// whereas a leaked master password could be reused elsewhere.
pub fn store_vault_key(key: &[u8; 32]) -> Result<(), String> {
    let encoded = Zeroizing::new(STANDARD.encode(key));
    Entry::new(SERVICE_NAME, VAULT_KEY_ENTRY)
        .and_then(|entry| entry.set_password(&encoded))
        .map_err(|e| format!("Failed to store the vault key in the keychain: {}", e))?;
    delete(LEGACY_PASSWORD_ENTRY)
}

/// Returns the stored vault key, or None if there is none.
pub fn retrieve_vault_key() -> Result<Option<Zeroizing<[u8; 32]>>, String> {
    read(VAULT_KEY_ENTRY)?
        .map(|encoded| decode_key(&encoded))
        .transpose()
}

/// Returns the master password stored by older versions, or None.
pub fn retrieve_legacy_password() -> Result<Option<Zeroizing<String>>, String> {
    read(LEGACY_PASSWORD_ENTRY)
}

/// Removes everything this app has stored in the keychain.
pub fn clear() -> Result<(), String> {
    // Attempt both deletions even if the first one fails.
    let vault_key = delete(VAULT_KEY_ENTRY);
    let legacy = delete(LEGACY_PASSWORD_ENTRY);
    vault_key.and(legacy)
}

fn decode_key(encoded: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let bytes = Zeroizing::new(
        STANDARD
            .decode(encoded)
            .map_err(|_| "Invalid vault key in the keychain".to_string())?,
    );
    let key: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "Invalid vault key in the keychain".to_string())?;
    Ok(Zeroizing::new(key))
}

fn read(entry_name: &str) -> Result<Option<Zeroizing<String>>, String> {
    match Entry::new(SERVICE_NAME, entry_name).and_then(|entry| entry.get_password()) {
        Ok(value) => Ok(Some(Zeroizing::new(value))),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("Failed to read from the keychain: {}", e)),
    }
}

fn delete(entry_name: &str) -> Result<(), String> {
    match Entry::new(SERVICE_NAME, entry_name).and_then(|entry| entry.delete_credential()) {
        // Without a credential store there is nothing stored to remove.
        Ok(()) | Err(Error::NoEntry) | Err(Error::NoDefaultStore) => Ok(()),
        Err(e) => Err(format!("Failed to remove the keychain entry: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_key_accepts_only_32_byte_keys() {
        let key = [7u8; 32];
        assert_eq!(*decode_key(&STANDARD.encode(key)).unwrap(), key);
        assert!(decode_key(&STANDARD.encode([7u8; 16])).is_err());
        assert!(decode_key("a legacy master password").is_err());
    }
}
