fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "session",
            "save_tasks",
            "hide_panel",
            "save_associate",
            "save_connection",
            "store_key",
            "history",
            "save_edit",
            "delete_entry",
            "retry_entry",
            "end_of_day",
            "copy_text",
        ]),
    ))
    .expect("failed to run tauri-build");
}
