fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "sparkle")]
    {
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/sparkle-sdk");
        println!("cargo:rerun-if-changed=packaging/updater.m");
        println!(
            "cargo:rerun-if-changed={}/Sparkle.framework/Sparkle",
            sdk.display()
        );
        cc::Build::new()
            .file("packaging/updater.m")
            .flag("-fobjc-arc")
            .flag(format!("-F{}", sdk.display()))
            .compile("nekora_updater");
        println!("cargo:rustc-link-search=framework={}", sdk.display());
        println!("cargo:rustc-link-lib=framework=Sparkle");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
    }
}
