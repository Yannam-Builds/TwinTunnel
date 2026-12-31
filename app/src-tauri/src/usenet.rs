use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub(super) async fn handoff_nzb(app: AppHandle, address: String, key: String) -> Result<bool, String> {
    ttcore::usenet::check(&address, &key).map_err(|error| error.to_string())?;
    let picker_lock = app.state::<crate::FolderPicker>();
    let _picker_guard = picker_lock.0.lock().await;
    let picker = app.dialog().file().set_title("Choose an NZB for local SABnzbd").add_filter("NZB", &["nzb"]);
    let selected = tokio::task::spawn_blocking(move || picker.blocking_pick_file())
        .await.map_err(|_| "Could not open the NZB picker.")?;
    let Some(file) = selected else { return Ok(false); };
    let path = file.into_path().map_err(|_| "Choose a local NZB file.")?;
    ttcore::usenet::send(&address, &key, &path).await.map_err(|error| error.to_string())?;
    Ok(true)
}
