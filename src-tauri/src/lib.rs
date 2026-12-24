pub mod clipboard;
pub mod commands;
pub mod engine;
pub mod settings;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(commands::AppState::default())
        .setup(|app| {
            #[cfg(windows)]
            {
                use tauri::Manager;
                use windows_sys::Win32::{
                    System::LibraryLoader::GetModuleHandleW,
                    UI::WindowsAndMessaging::{
                        LoadIconW, SendMessageW, ICON_BIG, IDI_APPLICATION, WM_SETICON,
                    },
                };

                // Tauri sets the small window icon. Windows also uses a large icon for the taskbar.
                if let Some(window) = app.get_webview_window("main") {
                    let hwnd = window.hwnd()?.0;
                    // SAFETY: Tauri embeds icon 32512 in this module. LoadIconW returns a
                    // shared icon that stays valid for the lifetime of the window.
                    unsafe {
                        let module = GetModuleHandleW(std::ptr::null());
                        if !module.is_null() {
                            let icon = LoadIconW(module, IDI_APPLICATION);
                            if !icon.is_null() {
                                SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
                            }
                        }
                    }
                }
            }
            let handle = app.handle().clone();
            std::thread::spawn(move || commands::warm_up(&handle));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_clip,
            commands::clip_keyframes,
            commands::clip_thumbs,
            commands::size_advice,
            commands::waveform,
            commands::waveform_part,
            commands::prepare_clip,
            commands::start_export,
            commands::cancel_export,
            commands::make_proxy,
            commands::initial_file,
            commands::copy_to_clipboard,
            commands::get_settings,
            commands::set_settings,
            commands::folder_exists,
            commands::cache_size,
            commands::clear_cache,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
