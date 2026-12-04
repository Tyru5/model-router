#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    desktop_core::maybe_run_internal_helper();
    // SAFETY: first thing in `main`, before Tauri or the session hub start threads.
    unsafe {
        desktop_core::init_process_env();
    }
    model_router_desktop_lib::run();
}
