#[path = "loomlang/compiler.rs"]
mod loomlang;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=loomlang/compiler.rs");
    println!("cargo:rerun-if-changed=loomlang/runtime.loom");
    let generated = loomlang::compile(include_str!("loomlang/runtime.loom"))
        .unwrap_or_else(|error| panic!("loomlang/runtime.loom: {error}"));
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("loomlang_gen.rs"), generated).expect("write LoomLang reducers");

    // The native dialog stack imports `comctl32!TaskDialogIndirect`, which only
    // the version 6 common controls export. tauri-build embeds that manifest in
    // the app binary, but test binaries link no resource file and would bind the
    // System32 copy (5.82) at load time, so they never start
    // (`STATUS_ENTRYPOINT_NOT_FOUND`). Delay-loading the library keeps the import
    // out of the loader's startup work; the app, which does have the manifest,
    // still resolves version 6 on the first call.
    #[cfg(windows)]
    {
        println!("cargo:rustc-link-arg=/DELAYLOAD:comctl32.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }

    panda_onnx();
    macos_startup_order();
    link_compiler_rt();
    link_linux_cblas();
    tauri_build::build()
}

/// `cfg(panda_onnx)`: targets whose `pandacode-profiler` helper can run Panda Router's ONNX profiler.
/// No prebuilt ONNX Runtime links and runs on baseline x86_64 hardware: there is none for Intel macOS,
/// the Linux one needs glibc 2.38 (releases build on Ubuntu 22.04), and the Windows one is built with
/// /arch:AVX2 (its static initializers crash with 0xc000001d on older CPUs). Other targets route with
/// the keyword heuristic. Keep in step with engines/profiler (build.rs and Cargo.toml).
fn panda_onnx() {
    println!("cargo:rustc-check-cfg=cfg(panda_onnx)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if matches!(
        (os.as_str(), arch.as_str()),
        ("macos" | "linux" | "windows", "aarch64")
    ) {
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
    let Ok(output) = std::process::Command::new("xcrun")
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

/// Places the cold-launch functions together at the start of `__text`, so a launch pages in one
/// run of the binary instead of scattered pages. Release only: debug builds link incrementally.
fn macos_startup_order() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || std::env::var("PROFILE").as_deref() != Ok("release")
    {
        return;
    }
    println!("cargo:rerun-if-changed=macos-startup.order");
    let order = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("macos-startup.order");
    // `-Xlinker` passes each argument whole; `-Wl,` would split a checkout path at its commas.
    for argument in ["-order_file".into(), order.display().to_string()] {
        println!("cargo:rustc-link-arg-bin=pandacode=-Xlinker");
        println!("cargo:rustc-link-arg-bin=pandacode={argument}");
    }
}

/// Split Netlib BLAS distros (such as Arch/CachyOS) ship `cblas.h` and `libcblas.so` separately
/// from `libblas.so`. `transcribe-cpp-sys` enables `TRANSCRIBE_HAS_BLAS` whenever `cblas.h` is
/// present, but only links `-lblas`, leaving `cblas_sgemm`/`cblas_sgemv` unresolved unless
/// `libcblas` is linked too.
fn link_linux_cblas() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux")
        || std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok(std::env::consts::ARCH)
    {
        return;
    }
    let Ok(output) = std::process::Command::new("pkg-config")
        .args(["--libs", "cblas"])
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    for token in String::from_utf8_lossy(&output.stdout).split_whitespace() {
        if let Some(dir) = token.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={dir}");
        } else if let Some(lib) = token.strip_prefix("-l") {
            println!("cargo:rustc-link-lib={lib}");
        }
    }
}
