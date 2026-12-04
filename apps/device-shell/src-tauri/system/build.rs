//! Hands the Swift half (`ios/`) to the app's Xcode build. Android and the
//! desktop have no native half yet.

fn main() {
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
