//! VRV (REBORN) test player: plays one local file through Veyra's engine in a
//! plain window, with presets on number keys and live stats.
//!
//!   cargo run -p testplayer --release -- "D:\anime\ep01.mkv" [--preset 1]
//!
//! Keys
//!   Space        pause / play          Left/Right  seek -10 s / +10 s
//!   Up/Down      volume                M           mute
//!   0            preset: Off (plain playback)
//!   1            preset: Veyra parity (your Veyra settings)
//!   2            preset: Anime 144 (VFG 6X, keeps 24 fps timing)
//!   3            preset: DLSS FG 4X + RTX Video SR (optical flow path)
//!   4            preset: SR only (RTX Video SR High bitrate Ultra)
//!   S            print a full snapshot  Esc / Q     quit
use std::time::{Duration, Instant};

use player::{Engine, FgBackend, Settings, SrTarget, Transport};
use tao::dpi::LogicalSize;
use tao::event::{ElementState, Event, KeyEvent, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::keyboard::{Key, KeyCode};
use tao::platform::windows::WindowExtWindows;
use tao::window::WindowBuilder;

// Veyra codes (EnhancementSettings.h): RTX Video SR family/tier -> videoSrQuality.
const VSR_STANDARD_ULTRA: u32 = 4;
const VSR_HIGH_BITRATE_ULTRA: u32 = 15 + 4;
const SR_NIS: u32 = 24;
const PRESCALE_1440: u32 = 4; // SrPrescale::P1440; with double SR = "reduce the first result to"
const CONTENT_TRANSPORT: u32 = 0; // keep the file's own timing
const CONTENT_AUTO: u32 = 1; // automatic duplicate removal

fn preset(n: u8) -> (&'static str, Settings) {
    let mut s = Settings::default();
    match n {
        1 => {
            // Your Veyra screenshots (2026-11-28).
            s.denoise = Some((0.20, 0.60));
            s.sr = true;
            s.sr_target = SrTarget::Uhd4K;
            s.video_sr_quality = VSR_HIGH_BITRATE_ULTRA;
            s.dual_sr = Some((SrTarget::Uhd4K, SR_NIS));
            s.sr_prescale = PRESCALE_1440;
            s.video_hdr = true;
            s.fg_backend = FgBackend::Vfg;
            s.multiplier = 4;
            s.vfg_quality = 1; // Medium
            s.fg_adaptive = true;
            s.pacing_repair = true;
            s.flow_quality = 2;
            s.content_rate = CONTENT_AUTO;
            ("Veyra parity", s)
        }
        2 => {
            s.denoise = Some((0.15, 0.50));
            s.sr = true;
            s.video_sr_quality = VSR_HIGH_BITRATE_ULTRA;
            s.fg_backend = FgBackend::Vfg;
            s.multiplier = 6; // 24 fps -> 144 fps
            s.vfg_quality = 2; // High
            s.content_rate = CONTENT_TRANSPORT;
            s.subtitle_hold = true;
            ("Anime 144 (VFG 6X)", s)
        }
        3 => {
            s.sr = true;
            s.video_sr_quality = VSR_STANDARD_ULTRA;
            s.fg_backend = FgBackend::Dlss;
            s.multiplier = 4;
            s.flow_quality = 2;
            s.fg_motion_refine = true;
            ("DLSS FG 4X + RTX VSR", s)
        }
        4 => {
            s.sr = true;
            s.video_sr_quality = VSR_HIGH_BITRATE_ULTRA;
            ("SR only", s)
        }
        _ => ("Off", s),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_preset_passes_veyras_validation() {
        for n in 0..=4 {
            let (name, s) = super::preset(n);
            s.validate().unwrap_or_else(|e| panic!("preset {n} {name}: {e}"));
        }
    }
}

fn apply(engine: &Engine, n: u8) {
    let (name, s) = preset(n);
    match engine.set_settings(&s) {
        Ok(()) => println!("[preset] {n}: {name}"),
        Err(e) => println!("[preset] {n}: {name} NOT applied: {e}"),
    }
}

fn line(s: &player::Snapshot) -> String {
    let t = |v: f64| format!("{:02}:{:02}", (v / 60.0) as u64, (v % 60.0) as u64);
    let on = |b: bool| if b { "on " } else { "off" };
    let fps = s.submission_fps.map(|f| format!("{f:.1}")).unwrap_or_else(|| "-".into());
    let low = s.submission_low1_fps.map(|f| format!("{f:.1}")).unwrap_or_else(|| "-".into());
    format!(
        "{:?} {}/{} | src {}x{} {:.2}fps content {} | out {} fps (1% {}) | SR {} FG {} x{} HDR {} | frames {} gen {} skipped {} | audio {} tracks {} sel {} vol {:.0}%{} dev 0x{:08X} waits {} | {}{}",
        s.transport, t(s.position_s), t(s.duration_s), s.source_size.0, s.source_size.1,
        s.nominal_source_fps, s.content_fps, fps, low, on(s.sr_active), on(s.fg_active),
        s.preview_fg_multiplier, on(s.video_hdr_active), s.frames, s.generated, s.preview_skipped,
        on(s.audio_available), s.audio_tracks, s.selected_audio_track, s.volume * 100.0,
        if s.muted { " MUTED" } else { "" }, s.audio_endpoint_error as u32, s.audio_video_waits,
        s.status, if s.backend_warning.is_empty() { String::new() } else { format!(" | WARN {}", s.backend_warning) }
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut start_preset = 1u8;
    while let Some(a) = args.next() {
        if a == "--preset" {
            start_preset = args.next().and_then(|v| v.parse().ok()).unwrap_or(1);
        } else {
            path = Some(a);
        }
    }

    // Veyra's own UI thread runs COM apartment-threaded; match it.
    // SAFETY: called once on this thread before any COM use.
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }

    // Veyra's own log, next to the exe: target/release/logs/vrv-testplayer.log
    let log = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("logs")));
    if let Some(dir) = log {
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("vrv-testplayer.log");
        match player::open_log(&file.to_string_lossy()) {
            Ok(()) => println!("[log] {}", file.display()),
            Err(e) => println!("[log] could not open {}: {e}", file.display()),
        }
    }

    match player::runtime_info() {
        Ok(i) => println!(
            "[runtime] root={} | shaders {} | DLSS SR {} FG {} | RTX VSR {} HDR {} | VFG {} | VFX SR {}",
            i.app_root, i.shaders_present, i.dlss_sr, i.dlss_fg, i.rtx_video_sr, i.rtx_video_hdr, i.vfg, i.vfx_video_sr
        ),
        Err(e) => println!("[runtime] unavailable: {e}"),
    }

    let Some(path) = path else {
        println!("usage: vrv-testplayer <video file> [--preset 0-4]");
        return;
    };
    if !std::path::Path::new(&path).is_file() {
        println!("not a file: {path}");
        return;
    }

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("VRV (REBORN) test player")
        .with_inner_size(LogicalSize::new(1280.0, 720.0))
        .build(&event_loop)
        .expect("window");

    let engine = Engine::new().expect("engine");
    apply(&engine, start_preset);
    // The window already has its final size (Veyra samples it once at open).
    let hwnd = window.hwnd() as *mut std::ffi::c_void;
    if let Err(e) = engine.open(hwnd, &path) {
        println!("[open] failed: {e}");
        return;
    }
    println!("[open] {path}");
    println!("keys: Space pause | <-/-> seek 10s | Up/Down volume | M mute | 0-4 presets | S snapshot | Esc quit");

    let mut paused = false;
    let mut volume = 1.0f32;
    let mut muted = false;
    let mut next_tick = Instant::now() + Duration::from_secs(1);
    let mut engine = Some(engine);

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(next_tick);
        let Some(e) = engine.as_ref() else { return };
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                next_tick = Instant::now() + Duration::from_secs(1);
                if let Ok(s) = e.snapshot() {
                    let l = line(&s);
                    println!("{l}");
                    window.set_title(&format!("VRV (REBORN) test | {}", l.chars().take(160).collect::<String>()));
                    if matches!(s.transport, Transport::Ended | Transport::Failed) && !s.running {
                        println!("[end] {:?}: {}", s.transport, s.status);
                    }
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                let _ = e.stop();
                engine = None; // joins the engine before the window goes away
                *flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::KeyboardInput { event: KeyEvent { physical_key, logical_key, state: ElementState::Pressed, .. }, .. },
                ..
            } => match physical_key {
                KeyCode::Space => {
                    paused = !paused;
                    let _ = e.pause(paused);
                }
                KeyCode::ArrowLeft | KeyCode::ArrowRight => {
                    if let Ok(s) = e.snapshot() {
                        let d = if physical_key == KeyCode::ArrowLeft { -10.0 } else { 10.0 };
                        let _ = e.seek((s.position_s + d).max(0.0));
                    }
                }
                KeyCode::ArrowUp | KeyCode::ArrowDown => {
                    volume = (volume + if physical_key == KeyCode::ArrowUp { 0.1 } else { -0.1 }).clamp(0.0, 2.0);
                    let _ = e.set_volume(volume, muted);
                    println!("[volume] {:.0}%", volume * 100.0);
                }
                KeyCode::KeyM => {
                    muted = !muted;
                    let _ = e.set_volume(volume, muted);
                }
                KeyCode::KeyS => {
                    if let Ok(s) = e.snapshot() {
                        println!("{s:#?}");
                    }
                }
                KeyCode::Escape | KeyCode::KeyQ => {
                    let _ = e.stop();
                    engine = None;
                    *flow = ControlFlow::Exit;
                }
                _ => {
                    if let Key::Character(c) = logical_key {
                        if let Some(d) = c.chars().next().and_then(|ch| ch.to_digit(10)) {
                            if d <= 4 {
                                apply(e, d as u8);
                            }
                        }
                    }
                }
            },
            _ => {}
        }
    });
}
