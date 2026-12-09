// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if payload_hub_lib::run_privileged_helper_from_args() {
        return;
    }
    payload_hub_lib::run()
}
