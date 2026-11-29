//! VRV (REBORN MP): a local anime/TV player on Veyra's enhancement engine.
//!
//! One window: the Slint interface (ui/*.slint), with the native window
//! Veyra's engine presents video into placed over the player's video area.
#![windows_subsystem = "windows"]

mod app;
mod art;
mod chapters;
mod display;
mod library;
mod meta;
mod nvidia;
mod presets;
mod preview;
mod status;
mod subs;
mod video;

slint::include_modules!();

pub use app::{on_art_ready, on_video_event};

fn main() {
    app::run();
}
