#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod linux_fonts;

fn main() {
    boot()
}

/// A stable symbol on macOS for macos-startup.order.
#[cfg_attr(target_os = "macos", export_name = "pandacode_boot_main")]
#[inline(never)]
fn boot() {
    // An agent CLI started disclaimed (disclaim.rs): becomes that program, never the app.
    if pandacode_lib::handle_disclaim_exec() {
        return;
    }
    pandacode_lib::boot_mark("main");
    // The crash guard (crash_guard.rs): no GUI, watches the app and relaunches it after a crash.
    if pandacode_lib::handle_crash_guard() {
        return;
    }
    // Before anything spawns: Finder starts apps with room for only about 45 workers.
    pandacode_lib::raise_open_file_limit();
    // Before any GTK/WebKit init (Linux emoji freeze, issue #179).
    #[cfg(target_os = "linux")]
    linux_fonts::hide_colrv1_fonts();
    // First, while single-threaded: agents and tools inherit a PATH that finds `gh`, `node`…
    pandacode_lib::prepare_environment();
    if pandacode_lib::handle_usage_keychain_helper() {
        return;
    }
    // A cloud agent's bridge to its machine (docs/cloud-agents.md); exits when done.
    if pandacode_lib::handle_cloud_bridge() {
        return;
    }
    // The headless host (docs/headless.md): `pandacode serve` never returns on its own.
    if pandacode_lib::handle_serve() {
        return;
    }
    // `pandacode --version`: answers over SSH without starting the GUI or needing a display.
    if pandacode_lib::handle_version() {
        return;
    }
    pandacode_lib::run()
}
