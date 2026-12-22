use std::sync::Mutex;

use tauri::{
    menu::{MenuBuilder, MenuItem, MenuItemBuilder},
    tray::TrayIconBuilder,
    Emitter, Manager,
};
use zeroize::Zeroize;

mod commands;
mod crypto;
mod export;
mod import;
mod models;
mod otp;
mod proto;
mod state;
mod storage;

/// Holds references to tray menu items so their text can be updated at runtime.
struct TrayMenuItems {
    open: MenuItem<tauri::Wry>,
    lock: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

#[tauri::command]
fn update_tray_labels(
    tray_items: tauri::State<'_, TrayMenuItems>,
    open_label: String,
    lock_label: String,
    quit_label: String,
) -> Result<(), String> {
    tray_items
        .open
        .set_text(&open_label)
        .map_err(|e| e.to_string())?;
    tray_items
        .lock
        .set_text(&lock_label)
        .map_err(|e| e.to_string())?;
    tray_items
        .quit
        .set_text(&quit_label)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Brings the main window to the front, whether it is hidden or minimized.
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Err(e) = crypto::keychain::init() {
        eprintln!("Warning: failed to initialize keychain: {}", e);
    }
    tauri::Builder::default()
        // Must be the first plugin. Each instance keeps its own copy of the
        // vault in memory, so two of them would overwrite each other's changes.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![]),
        ))
        .plugin(tauri_plugin_shell::init())
        .manage(Mutex::new(state::AppState::default()))
        .invoke_handler(tauri::generate_handler![
            commands::auth::is_vault_setup,
            commands::auth::setup_vault,
            commands::auth::unlock_vault,
            commands::auth::lock_vault,
            commands::auth::change_password,
            commands::auth::try_stored_password,
            commands::accounts::get_accounts,
            commands::accounts::add_account,
            commands::accounts::update_account,
            commands::accounts::delete_account,
            commands::accounts::reorder_accounts,
            commands::accounts::validate_secret,
            commands::codes::get_all_codes,
            commands::codes::increment_hotp,
            commands::settings::get_settings,
            commands::settings::update_settings,
            commands::settings::get_categories,
            commands::import_export::import_from_uri,
            commands::import_export::import_from_qr_image,
            commands::import_export::import_from_file,
            commands::import_export::export_backup,
            commands::import_export::import_backup,
            commands::import_export::export_plain,
            commands::import_export::export_to_file,
            commands::import_export::copy_account_uri,
            commands::import_export::export_account_qr,
            commands::import_export::export_google_qr,
            update_tray_labels,
        ])
        .setup(|app| {
            // Create menu items (default English, updated by frontend on init)
            let open = MenuItemBuilder::with_id("open", "Open").build(app)?;
            let lock = MenuItemBuilder::with_id("lock", "Lock").build(app)?;
            let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;

            // Store menu item handles for dynamic label updates
            app.manage(TrayMenuItems {
                open: open.clone(),
                lock: lock.clone(),
                quit: quit.clone(),
            });

            // Build the tray menu
            let menu = MenuBuilder::new(app)
                .item(&open)
                .item(&lock)
                .separator()
                .item(&quit)
                .build()?;

            // Build the tray icon
            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().cloned().unwrap())
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| {
                    match event.id().as_ref() {
                        "open" => show_main_window(app),
                        "lock" => {
                            let state = app.state::<Mutex<state::AppState>>();
                            if let Ok(mut s) = state.lock() {
                                // Zeroize sensitive data before dropping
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
                            }
                            // Emit event to frontend so UI reflects the locked state
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.emit("vault-locked", ());
                            }
                        }
                        "quit" => {
                            app.exit(0);
                        }
                        _ => {}
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::DoubleClick { .. } = event {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            // The window is created hidden so that it never flashes on screen
            // when the app is set to start in the tray.
            if !storage::vault::load_settings(app.handle()).start_minimized {
                show_main_window(app.handle());
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if storage::vault::load_settings(window.app_handle()).minimize_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
