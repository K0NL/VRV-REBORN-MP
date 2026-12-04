//! Veyra 2.2.3's playback thread is a plain std::thread, so it gets the exe's
//! default stack, and EngineController::run alone takes 905 KiB: reserve
//! 8 MiB like Veyra's own app (same as crates/vrv/build.rs).
fn main() {
    println!("cargo:rustc-link-arg-bins=/STACK:8388608");
}
