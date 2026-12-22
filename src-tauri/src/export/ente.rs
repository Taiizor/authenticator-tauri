use crate::models::account::Account;
use crate::otp::totp::account_to_otpauth_uri;
use serde_json::json;

/// Serializes accounts to Ente Auth's plain-text format: one otpauth:// URI per
/// line, with the category stored as a tag in the `codeDisplay` parameter.
pub fn serialize_ente(accounts: &[Account]) -> Result<Vec<u8>, String> {
    let mut out = String::new();
    for a in accounts {
        out.push_str(&account_to_otpauth_uri(a));
        if let Some(category) = a.category.as_deref().filter(|c| !c.is_empty()) {
            let display = json!({ "tags": [category] }).to_string();
            out.push_str("&codeDisplay=");
            out.push_str(&urlencoding::encode(&display));
        }
        out.push('\n');
    }
    Ok(out.into_bytes())
}
