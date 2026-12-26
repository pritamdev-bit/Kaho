fn main() {
    // Declare every app command so Tauri enforces the capability ACL per window. Without this
    // manifest all app commands are callable from every window (including the pill).
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "get_status",
                "get_settings",
                "save_settings",
                "list_models",
                "download_model",
                "delete_model",
                "quit_app",
            ]),
        ),
    )
    .expect("failed to run tauri-build");
}
