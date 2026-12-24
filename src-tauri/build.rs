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
    tauri_build::build()
}

/// `cfg(panda_onnx)`: targets whose `pandacode-profiler` helper can run Panda Router's ONNX profiler.
/// arm64 targets link a prebuilt static ONNX Runtime. x86_64 Linux (glibc) loads Microsoft's shared
/// library at runtime (`ort`'s `load-dynamic`), downloaded and checked like the model, so the Ubuntu
/// 22.04 baseline is unchanged and older glibc keeps the keyword heuristic (`unsupported_os` in
/// model_routing.rs). No prebuilt runtime runs on Intel macOS, x86_64 Windows is built with
/// /arch:AVX2 (its static initializers crash with 0xc000001d on older CPUs). Other targets route with
/// the keyword heuristic. Keep in step with engines/profiler (build.rs and Cargo.toml).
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

/// Places the cold-launch functions together at the start of `__text`, so a launch pages in one
/// run of the binary instead of scattered pages. Release only: debug builds link incrementally.
fn macos_startup_order() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || std::env::var("PROFILE").as_deref() != Ok("release")
    {
        return;
    }
    println!("cargo:rerun-if-changed=macos-startup.order");
    let order = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("macos-startup.order");
    // `-Xlinker` passes each argument whole; `-Wl,` would split a checkout path at its commas.
    for argument in ["-order_file".into(), order.display().to_string()] {
        println!("cargo:rustc-link-arg-bin=pandacode=-Xlinker");
        println!("cargo:rustc-link-arg-bin=pandacode={argument}");
    }
}
