use crate::models::account::{Account, Algorithm, OtpType};
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Error returned for an encrypted export when no password was given.
/// The frontend matches this exact text to ask for one.
pub const PASSWORD_REQUIRED: &str = "PASSWORD_REQUIRED";

const SLOT_TYPE_PASSWORD: u32 = 1;
/// Upper bound for scrypt's memory use, so a crafted file cannot exhaust it.
/// Aegis itself uses 32 MiB.
const MAX_SCRYPT_MEMORY: u64 = 512 * 1024 * 1024;
const MAX_SCRYPT_PARALLELISM: u32 = 16;

#[derive(Deserialize)]
struct AegisExport {
    #[serde(default)]
    header: AegisHeader,
    /// An `AegisDb` object, or a base64 string if the export is encrypted.
    db: serde_json::Value,
}

#[derive(Default, Deserialize)]
struct AegisHeader {
    slots: Option<Vec<AegisSlot>>,
    params: Option<AegisCipherParams>,
}

/// A copy of the master key, encrypted with one of the user's credentials.
/// The scrypt fields are only present in password slots.
#[derive(Deserialize)]
struct AegisSlot {
    #[serde(rename = "type")]
    slot_type: u32,
    key: String,
    key_params: AegisCipherParams,
    #[serde(default)]
    n: u64,
    #[serde(default)]
    r: u32,
    #[serde(default)]
    p: u32,
    #[serde(default)]
    salt: String,
}

#[derive(Deserialize)]
struct AegisCipherParams {
    nonce: String,
    tag: String,
}

#[derive(Deserialize)]
struct AegisDb {
    entries: Vec<AegisEntry>,
    #[serde(default)]
    groups: Vec<AegisGroup>,
}

#[derive(Deserialize)]
struct AegisGroup {
    uuid: String,
    name: String,
}

#[derive(Deserialize)]
struct AegisEntry {
    #[serde(rename = "type")]
    entry_type: String,
    name: String,
    issuer: Option<String>,
    /// Group name, used up to content version 2.
    group: Option<String>,
    /// Group UUIDs, used since content version 3.
    #[serde(default)]
    groups: Vec<String>,
    info: AegisInfo,
    // Custom round-trip extensions (ignored by official Aegis).
    #[serde(default)]
    color: Option<String>,
    #[serde(default, rename = "icon_name")]
    icon_name: Option<String>,
}

#[derive(Deserialize)]
struct AegisInfo {
    secret: String,
    algo: Option<String>,
    digits: Option<u32>,
    period: Option<u32>,
    counter: Option<u64>,
}

/// Parses an Aegis Authenticator JSON export, plain or encrypted, into a list
/// of Accounts. See: <https://github.com/beemdevelopment/Aegis/blob/master/docs/vault.md>
///
/// Returns `PASSWORD_REQUIRED` if the export is encrypted and `password` is
/// missing or empty.
pub fn parse_aegis(data: &[u8], password: Option<&str>) -> Result<Vec<Account>, String> {
    let export: AegisExport =
        serde_json::from_slice(data).map_err(|e| format!("Invalid Aegis JSON: {}", e))?;

    let db: AegisDb = match export.db {
        serde_json::Value::String(encrypted) => {
            let password = password
                .filter(|p| !p.is_empty())
                .ok_or_else(|| PASSWORD_REQUIRED.to_string())?;
            let content = decrypt_db(&export.header, &encrypted, password)?;
            serde_json::from_slice(&content)
        }
        plain => serde_json::from_value(plain),
    }
    .map_err(|e| format!("Invalid Aegis vault content: {}", e))?;

    let group_names: HashMap<String, String> =
        db.groups.into_iter().map(|g| (g.uuid, g.name)).collect();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let mut accounts = Vec::new();

    for entry in db.entries {
        let otp_type = match entry.entry_type.to_lowercase().as_str() {
            "hotp" => OtpType::Hotp,
            "totp" => OtpType::Totp,
            other => {
                // Skip unsupported types (e.g. steam, yandex)
                eprintln!("Skipping unsupported Aegis entry type: {}", other);
                continue;
            }
        };

        let algorithm = match entry
            .info
            .algo
            .as_deref()
            .unwrap_or("SHA1")
            .to_uppercase()
            .as_str()
        {
            "SHA256" => Algorithm::SHA256,
            "SHA512" => Algorithm::SHA512,
            _ => Algorithm::SHA1,
        };

        let counter = if otp_type == OtpType::Hotp {
            entry.info.counter.or(Some(0))
        } else {
            None
        };

        let category = entry.group.or_else(|| {
            entry
                .groups
                .iter()
                .find_map(|uuid| group_names.get(uuid).cloned())
        });

        let account = Account {
            id: uuid::Uuid::new_v4().to_string(),
            name: entry.name,
            issuer: entry.issuer,
            secret: entry.info.secret,
            otp_type,
            digits: entry.info.digits.unwrap_or(6),
            period: entry.info.period.unwrap_or(30),
            algorithm,
            counter,
            category,
            icon: entry.icon_name,
            color: entry.color,
            sort_order: accounts.len() as i32,
            created_at: now,
        };

        accounts.push(account);
    }

    Ok(accounts)
}

/// Unwraps the master key from a password slot and decrypts the vault content.
fn decrypt_db(
    header: &AegisHeader,
    encrypted: &str,
    password: &str,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let params = header
        .params
        .as_ref()
        .ok_or_else(|| "Aegis export has no encryption parameters".to_string())?;
    let ciphertext = STANDARD
        .decode(encrypted)
        .map_err(|e| format!("Base64 decode error: {}", e))?;

    let mut password_slots = header
        .slots
        .iter()
        .flatten()
        .filter(|slot| slot.slot_type == SLOT_TYPE_PASSWORD)
        .peekable();
    if password_slots.peek().is_none() {
        return Err("Aegis export is not protected by a password".to_string());
    }

    for slot in password_slots {
        let slot_key = derive_slot_key(slot, password)?;
        let wrapped_key = decode_hex(&slot.key)?;
        // Decryption fails if the password does not belong to this slot.
        if let Some(master_key) = open(&slot_key[..], &slot.key_params, &wrapped_key)? {
            return open(&master_key, params, &ciphertext)?
                .ok_or_else(|| "Aegis export is corrupted".to_string());
        }
    }

    Err("Wrong password".to_string())
}

fn derive_slot_key(slot: &AegisSlot, password: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let memory = slot.n.saturating_mul(128).saturating_mul(u64::from(slot.r));
    if !slot.n.is_power_of_two() || memory > MAX_SCRYPT_MEMORY || slot.p > MAX_SCRYPT_PARALLELISM {
        return Err("Unsupported key derivation parameters in Aegis export".to_string());
    }

    let params = scrypt::Params::new(slot.n.ilog2() as u8, slot.r, slot.p)
        .map_err(|e| format!("Scrypt params error: {}", e))?;
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt::scrypt(
        password.as_bytes(),
        &decode_hex(&slot.salt)?,
        &params,
        &mut key[..],
    )
    .map_err(|e| format!("Scrypt error: {}", e))?;
    Ok(key)
}

/// Decrypts AES-256-GCM data whose tag is stored separately. Returns `None` if
/// authentication fails, i.e. if the key is wrong or the data was altered.
fn open(
    key: &[u8],
    params: &AegisCipherParams,
    ciphertext: &[u8],
) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let nonce_bytes = decode_hex(&params.nonce)?;
    let nonce =
        Nonce::try_from(nonce_bytes.as_slice()).map_err(|e| format!("Invalid nonce: {}", e))?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("Cipher init error: {}", e))?;

    let mut sealed = ciphertext.to_vec();
    sealed.extend_from_slice(&decode_hex(&params.tag)?);
    Ok(cipher
        .decrypt(&nonce, sealed.as_slice())
        .ok()
        .map(Zeroizing::new))
}

fn decode_hex(value: &str) -> Result<Vec<u8>, String> {
    hex::decode(value).map_err(|e| format!("Invalid hex value in Aegis export: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn content() -> serde_json::Value {
        json!({
            "version": 3,
            "entries": [{
                "type": "totp",
                "uuid": "3ae6f1ad-2e65-4ed2-a953-1ec0dff2386d",
                "name": "user@example.com",
                "issuer": "Example",
                "info": { "secret": "JBSWY3DPEHPK3PXP", "algo": "SHA256", "digits": 8, "period": 60 },
                "groups": ["group-1"]
            }],
            "groups": [{ "uuid": "group-1", "name": "Work" }]
        })
    }

    /// Encrypts and returns (ciphertext, cipher params).
    fn seal(key: &[u8; 32], nonce: [u8; 12], data: &[u8]) -> (Vec<u8>, serde_json::Value) {
        let mut sealed = Aes256Gcm::new_from_slice(key)
            .unwrap()
            .encrypt(&Nonce::from(nonce), data)
            .unwrap();
        let tag = sealed.split_off(sealed.len() - 16);
        let params = json!({ "nonce": hex::encode(nonce), "tag": hex::encode(tag) });
        (sealed, params)
    }

    fn encrypted_export(password: &str, n: u64) -> Vec<u8> {
        let (master_key, salt) = ([5u8; 32], [9u8; 32]);
        let mut slot_key = [0u8; 32];
        let scrypt_params = scrypt::Params::new(4, 8, 1).unwrap();
        scrypt::scrypt(password.as_bytes(), &salt, &scrypt_params, &mut slot_key).unwrap();

        let (key, key_params) = seal(&slot_key, [1; 12], &master_key);
        let (db, params) = seal(&master_key, [2; 12], content().to_string().as_bytes());
        json!({
            "version": 1,
            "header": {
                "slots": [
                    // A biometric slot, which cannot be used here.
                    { "type": 2, "uuid": "b", "key": "00", "key_params": { "nonce": "00", "tag": "00" } },
                    { "type": 1, "uuid": "p", "key": hex::encode(key), "key_params": key_params,
                      "n": n, "r": 8, "p": 1, "salt": hex::encode(salt) }
                ],
                "params": params
            },
            "db": STANDARD.encode(db)
        })
        .to_string()
        .into_bytes()
    }

    fn assert_content(accounts: &[Account]) {
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].name, "user@example.com");
        assert_eq!(accounts[0].secret, "JBSWY3DPEHPK3PXP");
        assert_eq!(accounts[0].algorithm, Algorithm::SHA256);
        assert_eq!(accounts[0].digits, 8);
        assert_eq!(accounts[0].category.as_deref(), Some("Work"));
    }

    #[test]
    fn parses_plain_export() {
        let header = json!({ "slots": null, "params": null });
        let export = json!({ "version": 1, "header": header, "db": content() }).to_string();
        assert_content(&parse_aegis(export.as_bytes(), None).unwrap());
    }

    #[test]
    fn decrypts_encrypted_export() {
        let export = encrypted_export("correct", 16);
        assert_content(&parse_aegis(&export, Some("correct")).unwrap());
        assert_eq!(
            parse_aegis(&export, Some("wrong")).unwrap_err(),
            "Wrong password"
        );
        assert_eq!(parse_aegis(&export, None).unwrap_err(), PASSWORD_REQUIRED);
        assert_eq!(
            parse_aegis(&export, Some("")).unwrap_err(),
            PASSWORD_REQUIRED
        );
    }

    #[test]
    fn rejects_unreasonable_scrypt_parameters() {
        for n in [0, 15, 1 << 40] {
            let error = parse_aegis(&encrypted_export("correct", n), Some("correct")).unwrap_err();
            assert!(error.contains("key derivation"), "n = {}: {}", n, error);
        }
    }
}
