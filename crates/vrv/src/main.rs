//! VRV (REBORN MP): a player for anime, films and TV on this PC.
//!
//! One window: the Slint interface (ui/*.slint), with the native window the
//! video engine draws into placed over the player's video area.
#![windows_subsystem = "windows"]

mod app;
mod art;
mod awake;
mod background;
mod card;
mod chapters;
mod delete;
mod discover;
mod display;
mod find;
mod finder;
mod gsync;
mod library;
mod far;
mod meta;
mod moved;
mod names;
mod nvidia;
mod overlay;
mod presets;
mod preview;
mod manage;
mod erase;
mod rename;
mod series;
mod sensors;
mod server;
mod shell;
mod subs;
mod there;
mod tmdb;
mod tmdb_meta;
mod tmdb_names;
mod torrents;
mod trial;
mod update;
mod video;
mod watch;
mod winter;

slint::include_modules!();

pub use app::{on_art_ready, on_video_event};

fn main() {
    app::run();
}
