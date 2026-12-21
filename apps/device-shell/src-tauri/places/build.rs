//! Hands the Swift half (`ios/`) to the app's iOS build. There is no
//! Android half: Android's address lookup comes with that platform
//! (ADR 0046 §4).

fn main() {
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
