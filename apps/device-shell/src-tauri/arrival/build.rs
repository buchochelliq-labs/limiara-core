//! Hands the Swift half (`ios/`) to the app's Xcode build. Android has no
//! half: the capability answers "not available" there (ADR 0041 §13).

fn main() {
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
