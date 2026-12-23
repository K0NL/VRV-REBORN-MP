//! VRV build tasks.
//!
//!   cargo xtask runtimes [--rtx-sdk-zip F] [--vfx-wheel F]
//!                                            install + check NVIDIA's own parts
//!   cargo xtask icon                         render ui/brand/vrv.ico and icon-256.png
//!   cargo xtask package [--installer]        stage the app folder (+ Inno Setup installer)
//!       --public  without NVIDIA's files     --version 2026.12.22
//!       --server <folder>  puts VRV Server in  --out <folder>
//!       --trial   a build that can be a test version (crates/vrv/src/trial.rs)
//!
//! Common option: --root <dir> (default C:\anime-build: what isn't in the
//! repository is there).
mod icon;
mod msvc;
mod notices;
mod package;
mod runtimes;
mod util;

use std::path::PathBuf;

pub type Result<T = ()> = std::result::Result<T, String>;

/// Parsed command line: the task, positional words, and --flags (with optional values).
pub struct Args {
    pub words: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(raw: Vec<String>, valued: &[&str]) -> Self {
        let (mut words, mut flags) = (Vec::new(), Vec::new());
        let mut it = raw.into_iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--") {
                if let Some((k, v)) = name.split_once('=') {
                    flags.push((k.to_string(), Some(v.to_string())));
                } else if valued.contains(&name) {
                    flags.push((name.to_string(), it.next()));
                } else {
                    flags.push((name.to_string(), None));
                }
            } else {
                words.push(a);
            }
        }
        Self { words, flags }
    }
    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|(k, _)| k == name)
    }
    pub fn value(&self, name: &str) -> Option<String> {
        self.flags.iter().rev().find(|(k, _)| k == name).and_then(|(_, v)| v.clone())
    }
    pub fn root(&self) -> PathBuf {
        self.value("root").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\anime-build"))
    }
}

fn main() {
    let mut raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() {
        eprintln!("usage: cargo xtask <runtimes|icon|package> [options]  (see crates/xtask/src/main.rs)");
        std::process::exit(2);
    }
    let task = raw.remove(0);
    let args = Args::parse(raw, &["root", "rtx-sdk-zip", "vfx-wheel", "out", "version", "server"]);
    let result = match task.as_str() {
        "runtimes" => runtimes::run(&args),
        "icon" => icon::run(&args),
        "package" => package::run(&args),
        other => Err(format!("unknown task `{other}`")),
    };
    if let Err(e) = result {
        eprintln!("xtask {task}: {e}");
        std::process::exit(1);
    }
}
