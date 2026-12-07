fn main() {
    // Google Play 要求 64 位原生库的 ELF LOAD 段按 16 KB 对齐；NDK 27 默认仍是 4 KB。
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let pointer_width = std::env::var("CARGO_CFG_TARGET_POINTER_WIDTH").unwrap_or_default();
    if target_os == "android" && pointer_width == "64" {
        println!("cargo:rustc-link-arg=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg=-Wl,-z,common-page-size=16384");
    }
    tauri_build::build()
}
