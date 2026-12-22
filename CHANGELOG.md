# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Import encrypted Aegis exports by entering their password
- Import Ente Auth's plain-text export
- "Start minimized" and "Remember on this device" now take effect

### Changed
- Only one instance of the app can run at a time; starting it again shows the open window
- The keychain stores the derived vault key instead of the master password; existing entries are migrated
- Every unencrypted export of the whole vault asks for the master password
- "Copy as URI" no longer passes the secret through the frontend and asks clipboard managers not to record it
- Ente Auth exports use Ente's own plain-text format instead of JSON

### Fixed
- An unreadable settings file no longer leads to the setup screen, and setup never overwrites an existing vault
- A second running instance could overwrite accounts saved by the first one
- Locking the vault during a password change could save an empty vault
- Turning off "Remember password" left the master password in the keychain
- `otpauth://hotp/` URIs and QR codes were rejected
- Imported accounts with unsupported digits or a zero period could make the app unusable
- 2FAS imports dropped the account name, and `.2fas` files could not be selected
- The issuer and category of an account could not be cleared

## [1.0.1] - 2026-03-16

### Fixed
- Accept OTP secrets shorter than 128 bits (e.g., Coolify 80-bit secrets)

## [1.0.0] - 2026-02-26

### Added
- TOTP and HOTP code generation (RFC 6238, RFC 4226)
- AES-256-GCM encrypted vault with Argon2id key derivation
- Import from Google Authenticator, Aegis, 2FAS, Ente Auth, CSV, QR codes
- Encrypted backup and restore
- Dark, Light, and System theme support
- English and Turkish language support
- System tray with minimize to tray
- Drag and drop account reordering
- Keyboard shortcuts (Ctrl+N, Ctrl+F, Ctrl+L, Ctrl+,)
- Auto-lock after inactivity
- Platform keychain integration
- Cross-platform support: Windows, macOS, Linux
