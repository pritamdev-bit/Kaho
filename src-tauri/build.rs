fn main() {
    // Re-run when the bundled frontend or the app icons change; otherwise `cargo build` can
    // keep a stale embedded dist/ and the old Windows icon resource.
    for path in [
        "../dist/index.html",
        "../dist/pill.html",
        "icons/icon.ico",
        "icons/icon.png",
        "icons/32x32.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }

    // Declare every app command so Tauri enforces the capability ACL per window. Without this
    // manifest all app commands are callable from every window (including the pill).
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "get_status",
            "get_settings",
            "save_settings",
            "list_models",
            "download_model",
            "delete_model",
            "list_input_devices",
            "set_input_device",
            "clear_history",
            "quit_app",
            "get_platform_info",
            "check_system",
            "finish_onboarding",
        ]),
    ))
    .expect("failed to run tauri-build");
}
