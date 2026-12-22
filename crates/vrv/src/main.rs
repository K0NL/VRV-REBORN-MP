//! VRV (REBORN MP): a local anime/TV player on Veyra's enhancement engine.
//!
//! One window: the Slint interface (ui/*.slint), with the native window
//! Veyra's engine presents video into placed over the player's video area.
#![windows_subsystem = "windows"]

mod app;
mod art;
mod background;
mod chapters;
mod delete;
mod discover;
mod display;
mod find;
mod finder;
mod gpu_load;
mod library;
mod meta;
mod moved;
mod nvdisplays;
mod nvidia;
mod obs;
mod overlay;
mod power;
mod presets;
mod preview;
mod recycle;
mod rename;
mod series;
mod sensors;
mod server;
mod shell;
mod status;
mod subs;
mod tmdb;
mod tmdb_meta;
mod torrents;
mod update;
mod video;
mod watch;

slint::include_modules!();

pub use app::{on_art_ready, on_video_event};

fn main() {
    app::run();
}
