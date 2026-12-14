//! Lingo for Android: a Tauri window showing the bundled web app, which talks
//! to the server at the address it was built with (`LINGO_SERVER`).
//!
//! Native features: the daily reminder (the web app works out the times, see
//! `app/src/native.rs`, and calls the commands below), and opening a new
//! release's download page in the phone's browser (the opener plugin).

#[cfg(mobile)]
mod reminders {
    use tauri::{AppHandle, Runtime};
    use tauri_plugin_notification::{NotificationExt, PermissionState, Schedule};

    /// Reminders use notification IDs `FIRST_ID..FIRST_ID + MAX_REMINDERS`.
    const FIRST_ID: i32 = 1000;
    const MAX_REMINDERS: usize = 31;

    /// Whether notifications may be shown, asking the user if they haven't
    /// decided yet.
    #[tauri::command]
    pub fn reminder_permission<R: Runtime>(app: AppHandle<R>) -> Result<bool, String> {
        let n = app.notification();
        let state = match n.permission_state().map_err(|e| e.to_string())? {
            PermissionState::Granted => PermissionState::Granted,
            _ => n.request_permission().map_err(|e| e.to_string())?,
        };
        Ok(state == PermissionState::Granted)
    }

    /// Replace the scheduled reminders with one at each time in `at`
    /// (Unix ms). An empty list turns them off.
    #[tauri::command]
    pub fn set_reminders<R: Runtime>(
        app: AppHandle<R>,
        at: Vec<f64>,
        title: String,
        body: String,
    ) -> Result<(), String> {
        let n = app.notification();
        let ids = (0..MAX_REMINDERS as i32).map(|i| FIRST_ID + i).collect();
        n.cancel(ids).map_err(|e| e.to_string())?;
        for (i, ms) in at.into_iter().take(MAX_REMINDERS).enumerate() {
            let date =
                time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000).map_err(|e| e.to_string())?;
            n.builder()
                .id(FIRST_ID + i as i32)
                .title(&title)
                .body(&body)
                // White Lingo glyph (gen/android/.../res/drawable/ic_stat_lingo.xml).
                .icon("ic_stat_lingo")
                .icon_color("#1D3A8A")
                .auto_cancel()
                .schedule(Schedule::At {
                    date,
                    repeating: false,
                    allow_while_idle: true,
                })
                .show()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(mobile)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        reminders::reminder_permission,
        reminders::set_reminders
    ]);
    builder
        .run(tauri::generate_context!())
        .expect("error while running Lingo");
}
