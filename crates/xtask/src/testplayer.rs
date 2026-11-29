//! `cargo xtask testplayer [video] [--preset 0-4]`: runs the console test
//! player. With no video, a file picker opens. Everything it prints is shown
//! and also saved to logs\testplayer-console-<time>.txt, to send as a file.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::util::{app_dir, mkdir};
use crate::{Args, Result};

pub fn run(args: &Args) -> Result {
    let app = app_dir();
    let exe = app.join(r"target\release\vrv-testplayer.exe");
    if !exe.is_file() {
        return Err(format!("not built yet: {} (cargo build -p testplayer --release)", exe.display()));
    }
    let preset: u32 = args.value("preset").map(|p| p.parse().map_err(|_| "--preset must be 0-4".to_string())).transpose()?.unwrap_or(1);
    if preset > 4 {
        return Err("--preset must be 0-4".into());
    }
    let video = match args.words.first() {
        Some(v) => v.clone(),
        None => match rfd::FileDialog::new()
            .set_title("VRV (REBORN) test player: pick a video")
            .add_filter("Video", &["mkv", "mp4", "m4v", "mov", "avi", "webm", "ts", "m2ts"])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            Some(f) => f.to_string_lossy().into_owned(),
            None => return Ok(()),
        },
    };
    let logs = app.join("logs");
    mkdir(&logs)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let console = logs.join(format!("testplayer-console-{stamp}.txt"));
    let file = Arc::new(Mutex::new(std::fs::File::create(&console).map_err(|e| e.to_string())?));

    println!("Playing: {video}  (preset {preset})");
    println!("Keys: Space pause | <-/-> seek 10s | Up/Down volume | M mute | 0-4 presets | S full stats | Esc quit");
    println!("Console copy: {}\n", console.display());
    let mut child = Command::new(&exe)
        .arg(&video)
        .args(["--preset", &preset.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Show and save both output streams as they arrive.
    let tee = |stream: Box<dyn std::io::Read + Send>, file: Arc<Mutex<std::fs::File>>| {
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(std::result::Result::ok) {
                println!("{line}");
                let _ = writeln!(file.lock().unwrap(), "{line}");
            }
        })
    };
    let a = tee(Box::new(child.stdout.take().unwrap()), file.clone());
    let b = tee(Box::new(child.stderr.take().unwrap()), file);
    let _ = child.wait();
    let _ = (a.join(), b.join());
    println!("\nDone. Send me these two files:\n  {}\n  {}", console.display(), app.join(r"target\release\logs\vrv-testplayer.log").display());
    Ok(())
}
