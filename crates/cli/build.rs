fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The main thread runs large async command frames; Windows gives it 1 MB, Linux 8 MB.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }
}
