//! Boxcar: the app around the link.

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_link::init())
        .plugin(tauri_plugin_files::init());

    #[cfg(desktop)]
    let builder = builder.manage(boxcar_hotspot::Hotspot);

    builder
        .run(tauri::generate_context!())
        .expect("error while running Boxcar");
}
