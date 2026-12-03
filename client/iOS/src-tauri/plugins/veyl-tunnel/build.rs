fn main() {
    // 让 tauri-plugin 在 iOS 构建时链接 ios/ 下的 Swift Package。
    tauri_plugin::Builder::new(&["ping"]).ios_path("ios").build();
}
