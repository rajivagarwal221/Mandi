fn main() {
    // Naming the commands here makes Tauri refuse them to any page that the
    // capability file doesn't list.
    let commands = tauri_build::AppManifest::new().commands(&[
        "contacts_allowed",
        "ask_for_contacts",
        "covered",
        "contact_hashes",
        "share",
        "open_telegram",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("could not prepare the Tauri build");
}
