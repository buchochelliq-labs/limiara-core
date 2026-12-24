//! Hands the Swift half (`ios/`) to the app's Xcode build. Android has no
//! half: the app has no map there (ADR 0041 §10).

fn main() {
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
