//! Lingo for Android: a Tauri window showing the bundled web app, which talks
//! to the server at the address it was built with (`LINGO_SERVER`).

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Lingo");
}
