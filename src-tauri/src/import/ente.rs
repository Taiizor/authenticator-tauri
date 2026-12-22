use crate::models::account::{Account, Algorithm, OtpType};
use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
struct EnteExport {
    items: Vec<EnteItem>,
}

#[derive(Deserialize)]
struct EnteItem {
    issuer: Option<String>,
    account: Option<String>,
    secret: String,
    #[serde(rename = "type")]
    otp_type: Option<String>,
    digits: Option<u32>,
    period: Option<u32>,
    algorithm: Option<String>,
    counter: Option<u64>,
    // Custom round-trip extensions (ignored by official Ente Auth).
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    category: Option<String>,
}

/// Display settings that Ente Auth appends to each URI as JSON.
#[derive(Deserialize)]
struct EnteCodeDisplay {
    #[serde(default)]
    tags: Vec<String>,
}

/// Parses an Ente Auth export into a list of Accounts.
///
/// Ente Auth's own plain-text export has one otpauth:// URI per line. Two JSON
/// layouts are accepted as well:
/// 1. An object with an `items` array, written by older versions of this app
/// 2. An array of otpauth:// URIs
pub fn parse_ente(data: &[u8]) -> Result<Vec<Account>, String> {
    // First, try parsing as structured Ente format with items
    if let Ok(export) = serde_json::from_slice::<EnteExport>(data) {
        return parse_ente_items(&export.items);
    }

    // Fallback: try parsing as a JSON array of otpauth:// URI strings
    if let Ok(uris) = serde_json::from_slice::<Vec<String>>(data) {
        return parse_ente_uris(&uris);
    }

    let uris: Vec<String> = String::from_utf8_lossy(data)
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("otpauth://"))
        .map(str::to_string)
        .collect();
    if uris.is_empty() {
        return Err(
            "Invalid Ente Auth export: expected the plain-text export with one otpauth:// URI per line"
                .to_string(),
        );
    }
    parse_ente_uris(&uris)
}

fn parse_ente_items(items: &[EnteItem]) -> Result<Vec<Account>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let mut accounts = Vec::new();

    for item in items {
        let otp_type = match item
            .otp_type
            .as_deref()
            .unwrap_or("totp")
            .to_lowercase()
            .as_str()
        {
            "hotp" => OtpType::Hotp,
            _ => OtpType::Totp,
        };

        let algorithm = match item
            .algorithm
            .as_deref()
            .unwrap_or("sha1")
            .to_uppercase()
            .as_str()
        {
            "SHA256" => Algorithm::SHA256,
            "SHA512" => Algorithm::SHA512,
            _ => Algorithm::SHA1,
        };

        let counter = if otp_type == OtpType::Hotp {
            item.counter.or(Some(0))
        } else {
            None
        };

        // Use account name, fall back to issuer, then "Unknown"
        let name = item
            .account
            .clone()
            .or_else(|| item.issuer.clone())
            .unwrap_or_else(|| "Unknown".to_string());

        let account = Account {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            issuer: item.issuer.clone(),
            secret: item.secret.clone(),
            otp_type,
            digits: item.digits.unwrap_or(6),
            period: item.period.unwrap_or(30),
            algorithm,
            counter,
            category: item.category.clone(),
            icon: item.icon.clone(),
            color: item.color.clone(),
            sort_order: accounts.len() as i32,
            created_at: now,
        };

        accounts.push(account);
    }

    Ok(accounts)
}

fn parse_ente_uris(uris: &[String]) -> Result<Vec<Account>, String> {
    let mut accounts = Vec::new();

    for uri in uris {
        let trimmed = uri.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Ente does not escape `#` in names, which would cut off the parameters.
        match crate::otp::totp::parse_otpauth_uri(&trimmed.replace('#', "%23")) {
            Ok(mut account) => {
                // The account name is optional in Ente.
                if account.name.is_empty() {
                    account.name = account
                        .issuer
                        .clone()
                        .unwrap_or_else(|| "Unknown".to_string());
                }
                account.category = first_tag(trimmed);
                accounts.push(account);
            }
            Err(e) => {
                eprintln!("Skipping invalid Ente URI: {}", e);
            }
        }
    }

    Ok(accounts)
}

/// Returns the first tag of an Ente URI, which serves as the category.
fn first_tag(uri: &str) -> Option<String> {
    let encoded = uri
        .split(['?', '&'])
        .find_map(|param| param.strip_prefix("codeDisplay="))?
        .replace('+', " ");
    let json = urlencoding::decode(&encoded).ok()?;
    let display: EnteCodeDisplay = serde_json::from_str(&json).ok()?;
    display.tags.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_text_export() {
        let export = "\
otpauth://totp/My App:user@example.com?algorithm=sha256&digits=8&issuer=My+App&period=60&secret=JBSWY3DPEHPK3PXP&codeDisplay=%7B%22pinned%22%3Afalse%2C%22tags%22%3A%5B%22Side+project%22%5D%7D
otpauth://hotp/Example:?algorithm=SHA1&digits=6&issuer=Example&period=30&secret=JBSWY3DPEHPK3PXP&counter=7

otpauth://totp/Example:user#1?algorithm=SHA1&digits=6&issuer=Example&period=30&secret=JBSWY3DPEHPK3PXP
otpauth://steam/Steam:user?algorithm=SHA1&digits=5&issuer=Steam&period=30&secret=JBSWY3DPEHPK3PXP
";
        let accounts = parse_ente(export.as_bytes()).unwrap();
        assert_eq!(accounts.len(), 3);

        assert_eq!(accounts[0].name, "user@example.com");
        assert_eq!(accounts[0].issuer.as_deref(), Some("My App"));
        assert_eq!(accounts[0].algorithm, Algorithm::SHA256);
        assert_eq!((accounts[0].digits, accounts[0].period), (8, 60));
        assert_eq!(accounts[0].category.as_deref(), Some("Side project"));

        assert_eq!(accounts[1].name, "Example");
        assert_eq!(accounts[1].otp_type, OtpType::Hotp);
        assert_eq!(accounts[1].counter, Some(7));

        assert_eq!(accounts[2].name, "user#1");
    }

    #[test]
    fn export_round_trips() {
        let mut accounts = parse_ente(
            b"otpauth://totp/Example:user?secret=JBSWY3DPEHPK3PXP&issuer=Example&digits=6&period=30",
        )
        .unwrap();
        accounts[0].category = Some("Work, \u{15f}ahsi & more".to_string());

        let restored = parse_ente(&crate::export::serialize_ente(&accounts).unwrap()).unwrap();
        assert_eq!(restored[0].name, accounts[0].name);
        assert_eq!(restored[0].secret, accounts[0].secret);
        assert_eq!(restored[0].category, accounts[0].category);
    }

    #[test]
    fn still_reads_json_written_by_older_versions() {
        let export = br#"{"items":[{"issuer":"Example","account":"user","secret":"JBSWY3DPEHPK3PXP","category":"Work"}]}"#;
        let accounts = parse_ente(export).unwrap();
        assert_eq!(accounts[0].name, "user");
        assert_eq!(accounts[0].category.as_deref(), Some("Work"));
    }

    #[test]
    fn rejects_unrelated_files() {
        assert!(parse_ente(b"name,secret\nuser,JBSWY3DPEHPK3PXP").is_err());
        assert!(parse_ente(br#"{"version":1,"encryptedData":"AAAA"}"#).is_err());
    }
}
