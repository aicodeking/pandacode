fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();
    }
    link_compiler_rt();
}

/// ggml's Metal backend uses `@available`, which calls compiler-rt's `__isPlatformVersionAtLeast`.
/// rustc links with `-nodefaultlibs`, so link the runtime explicitly.
fn link_compiler_rt() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("aarch64")
    {
        return;
    }
    let Ok(output) = std::process::Command::new("/usr/bin/xcrun")
        .args(["clang", "--print-resource-dir"])
        .output()
    else {
        return;
    };
    let dir =
        std::path::PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()).join("lib/darwin");
    if dir.join("libclang_rt.osx.a").is_file() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    }
}
