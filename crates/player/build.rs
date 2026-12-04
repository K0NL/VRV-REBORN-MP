//! The test programs of this crate start engines, and Veyra 2.2.3's playback
//! thread takes its stack size from the exe (EngineController::run alone
//! takes 905 KiB): reserve 8 MiB like Veyra's own app. Applies to this
//! crate's own test and example programs only; apps set it themselves.
fn main() {
    println!("cargo:rustc-link-arg=/STACK:8388608");
}
