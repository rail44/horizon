fn main() {
    // `wpe_display_headless_new` is in libWPEWebKit-2.0, which the
    // bindings' own build scripts already link.
    println!("cargo:rerun-if-changed=build.rs");
}
