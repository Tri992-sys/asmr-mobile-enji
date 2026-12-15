fn main() {
    println!("cargo:rerun-if-changed=src/ios_background.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }
    // Cross-host type checks do not link the final application. The real iOS
    // build always compiles the Objective-C coordinator below.
    if std::env::var_os("ASMR_SKIP_NATIVE_COMPILE").is_some() {
        return;
    }

    cc::Build::new()
        .file("src/ios_background.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("asmr_ios_background");

    for framework in ["Foundation", "Security", "UIKit"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
