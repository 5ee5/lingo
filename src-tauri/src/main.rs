// Desktop entry point (only used for quick local checks; Android starts in lib.rs).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    lingo_android::run();
}
