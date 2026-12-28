fn main() {
    tauri_build::build();
    // The Windows playback test links the same manifest as the app.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let out = std::env::var("OUT_DIR").expect("Cargo output directory");
        println!("cargo:rustc-link-search=native={out}");
    }
}
