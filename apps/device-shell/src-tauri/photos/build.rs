//! Hands the Swift half (`ios/`) to the app's iOS build. There is no
//! Android half yet.

fn main() {
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
