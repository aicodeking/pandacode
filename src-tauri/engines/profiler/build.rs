fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();
    }
    panda_onnx();
    link_compiler_rt();
}

/// `cfg(panda_onnx)`: targets that build Panda Router's ONNX profiler; the same predicate gates `ort`
/// and `tokenizers` in Cargo.toml. x86_64 Linux (glibc) loads ONNX Runtime at runtime (`load-dynamic`).
fn panda_onnx() {
    println!("cargo:rustc-check-cfg=cfg(panda_onnx)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if matches!(
        (os.as_str(), arch.as_str()),
        ("macos" | "linux" | "windows", "aarch64")
    ) || (os == "linux" && arch == "x86_64" && env == "gnu")
    {
        println!("cargo:rustc-cfg=panda_onnx");
    }
}

/// ONNX Runtime's prebuilt CoreML objects call `__isPlatformVersionAtLeast` (`@available`), which
/// lives in clang's compiler-rt; rustc links with `-nodefaultlibs`, so release builds fail without it.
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
