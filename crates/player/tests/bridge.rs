//! Bridge tests that never open a video (no GPU work): ABI layout, Veyra's
//! settings validation, engine lifetime, settings round-trip and snapshot.
use player::{Engine, Error, FgBackend, GpuPriority, Settings, SrTarget, Transport};

#[test]
fn version_matches_header() {
    assert_eq!(player::capi_version(), veyra_sys::VEYRA_CAPI_VERSION);
}

#[test]
fn defaults_are_veyras_and_valid() {
    let s = Settings::default();
    assert!(!s.sr && s.multiplier == 1, "Veyra defaults: SR off, FG off");
    assert_eq!(s.fg_backend, FgBackend::Dlss, "Veyra default FG backend");
    assert_eq!(s.sr_target, SrTarget::Uhd4K);
    assert_eq!(s.video_sr_quality, 2, "kDefaultVideoSrQuality");
    s.validate().expect("defaults validate");
}

#[test]
fn veyra_validation_runs_through_the_bridge() {
    // The user's "Veyra parity" preset: RTX VSR + VFG 4X Medium + denoise.
    let mut s = Settings::default();
    s.sr = true;
    s.denoise = Some((0.20, 0.60));
    s.video_hdr = true;
    s.fg_backend = FgBackend::Vfg;
    s.multiplier = 4;
    s.vfg_quality = 1;
    s.fg_adaptive = true;
    s.pacing_repair = true;
    s.content_rate = 1; // automatic duplicate removal
    s.validate().expect("parity preset is valid");

    // VFG goes up to 8X; 9X must be refused (same rule as Veyra's VfgSettingsTests).
    s.multiplier = 9;
    assert!(matches!(s.validate(), Err(Error::Invalid(_))), "9X rejected");

    // Unknown VFG quality is refused with a reason.
    s.multiplier = 6;
    s.vfg_quality = 99;
    match s.validate() {
        Err(Error::Invalid(why)) => assert!(!why.is_empty(), "reason text comes back"),
        other => panic!("expected Invalid, got {other:?}"),
    }

    // Denoise strength outside 0..1 is refused.
    let mut d = Settings::default();
    d.denoise = Some((1.5, 0.6));
    assert!(matches!(d.validate(), Err(Error::Invalid(_))));
}

#[test]
fn engine_lifetime_settings_and_snapshot_without_video() {
    let engine = Engine::new().expect("engine created");
    let snap = engine.snapshot().expect("snapshot");
    assert_eq!(snap.transport, Transport::Empty);
    assert!(!snap.running && !snap.failed);

    let mut s = Settings::default();
    s.sr = true;
    s.fg_backend = FgBackend::Vfg;
    s.multiplier = 6;
    s.vfg_quality = 2;
    s.content_rate = 1;
    engine.set_settings(&s).expect("kept for the next open");
    let back = engine.settings().expect("read back");
    assert_eq!(back, s, "settings round-trip through EnhancementSettings");

    // Turning FG off keeps the chosen backend (no silent switch back to DLSS).
    let mut off = back.clone();
    off.multiplier = 1;
    engine.set_settings(&off).expect("fg off");
    assert_eq!(engine.settings().unwrap().fg_backend, FgBackend::Vfg);

    engine.set_volume(0.8, false).expect("volume");
    engine.pause(true).expect("pause with nothing open is harmless");
    engine.stop().expect("stop with nothing open is harmless");
    drop(engine); // joins the engine's worker thread
}

#[test]
fn runtime_files_are_found() {
    let info = player::runtime_info().expect("runtime info");
    println!("{info:#?}");
    assert!(info.shaders_present, "shaders junctioned into the target dir");
    assert!(info.dlss_sr && info.dlss_fg, "DLSS 310.9.16 staged in runtime_local/nvidia");
    assert!(info.rtx_video_sr && info.rtx_video_hdr, "RTX Video SDK 1.1.0 (VSR 1.6, TrueHDR 1.1)");
    assert!(info.vfg, "NVIDIA VFG via nvidia-vfx 0.2.0.0 in runtime_local/nvidia/vfg");
    assert!(info.vfx_video_sr, "Video Effects SR (high bitrate / streaming)");
    assert!(info.rtx_video_sr_183, "VSR 1.8.3 (nvidia-vfx 0.2.0.0) in runtime_local/nvidia/vfg");
    assert!(info.app_root.ends_with("debug") || info.app_root.ends_with("release"), "app root is the cargo profile dir");
}

#[test]
fn log_file_gets_written_and_rotates_at_open() {
    let dir = std::env::temp_dir().join(format!("vrv-logtest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("engine.log");
    // v8: a log of 16 MiB or more from an earlier run becomes engine.old.log.
    std::fs::write(&file, vec![b'x'; 16 << 20]).unwrap();
    player::open_log(&file.to_string_lossy()).expect("log opens");
    let old = std::fs::metadata(dir.join("engine.old.log")).map(|m| m.len()).unwrap_or(0);
    assert_eq!(old, 16 << 20, "the earlier 16 MiB log moved to engine.old.log");
    let len = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(len > 0 && len < 1 << 20 && text.contains("log opened"), "a fresh file, first line written and flushed ({len} bytes): {text:?}");
    // v8: lines written just now are in the file after flush_log (Veyra
    // writes Info lines out every 250 ms, and VRV ends with TerminateProcess).
    // The downmix switch logs each change; no other test here touches it.
    player::set_stereo_downmix(true).unwrap();
    player::set_stereo_downmix(false).unwrap();
    let before = std::fs::read_to_string(&file).unwrap_or_default().contains("force stereo downmix=false");
    player::flush_log().expect("flush");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(text.contains("force stereo downmix=false"), "the newest line is written out: {text:?}");
    println!("newest line in the file before flush_log: {before}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v8_defaults_are_veyras_and_old_saves_get_them() {
    let s = Settings::default();
    assert_eq!(s.vsr_strength, player::DEFAULT_VSR_STRENGTH);
    assert_eq!(s.nis_sharpness, player::DEFAULT_NIS_SHARPNESS);
    assert_eq!(s.vfg_flow_resolution, player::DEFAULT_FLOW_RESOLUTION);
    assert_eq!(s.vfg_high_flow_resolution, player::DEFAULT_FLOW_RESOLUTION);
    assert!(!s.fg_border_guard && !s.fg_anti_flicker, "both off by default in Veyra 2.2.3");
    // Settings saved by an earlier VRV have none of the v8 keys.
    let mut v = serde_json::to_value(&s).unwrap();
    for k in ["vsr_strength", "nis_sharpness", "vfg_flow_resolution", "vfg_high_flow_resolution", "fg_border_guard", "fg_anti_flicker"] {
        assert!(v.as_object_mut().unwrap().remove(k).is_some(), "{k} is saved");
    }
    let old: Settings = serde_json::from_value(v).unwrap();
    assert_eq!(old, s, "an old save reads back with Veyra's defaults");
}

#[test]
fn v8_controls_validate_and_round_trip() {
    let mut s = Settings::default();
    s.sr = true;
    s.fg_backend = FgBackend::Vfg;
    s.multiplier = 4;
    s.vfg_quality = 3; // High + Medium: both flow resolutions apply
    s.vfg_flow_resolution = 720;
    s.vfg_high_flow_resolution = 416;
    s.vsr_strength = 60;
    s.nis_sharpness = 40;
    s.fg_border_guard = true;
    s.fg_anti_flicker = true;
    s.validate().expect("2.2.3 controls are valid");
    let e = Engine::new().unwrap();
    e.set_settings(&s).expect("kept for the next open");
    assert_eq!(e.settings().unwrap(), s, "round-trip through EnhancementSettings");

    let refused = |f: &dyn Fn(&mut Settings)| {
        let mut b = s.clone();
        f(&mut b);
        matches!(b.validate(), Err(Error::Invalid(_)))
    };
    assert!(refused(&|b| b.vfg_flow_resolution = 600), "Medium flow: 540/720/864/1080 only");
    assert!(refused(&|b| b.vfg_flow_resolution = 480), "480 is a High-model value");
    assert!(refused(&|b| b.vfg_high_flow_resolution = 720), "High flow: 540/480/448/416/384 only");
    assert!(refused(&|b| b.vsr_strength = 101));
    assert!(refused(&|b| b.nis_sharpness = 101));

    // The 1:1 Deblur tiers and NIS are SR choices of their own.
    for q in [12, 13, 14, 15, 24] {
        let mut d = Settings::default();
        d.sr = true;
        d.video_sr_quality = q;
        d.validate().unwrap_or_else(|e| panic!("video_sr_quality {q}: {e}"));
    }
}

#[test]
fn gpu_priority_requests_are_kept() {
    // No GPU session in this process, so nothing is applied yet (Pending);
    // an automatic Realtime would run at High until fullscreen is confirmed.
    player::request_gpu_priority(GpuPriority::Realtime, true).expect("request");
    let a = player::gpu_priority().expect("status");
    assert_eq!(a.requested, GpuPriority::Realtime);
    assert!(a.automatic);
    player::request_gpu_priority(GpuPriority::High, false).expect("back to Veyra's default");
    let b = player::gpu_priority().expect("status");
    assert_eq!(b.requested, GpuPriority::High);
    assert!(!b.automatic && !b.auto_held && !b.overload_capped);
    assert!(b.revision > a.revision, "every change bumps the revision");
}

#[test]
fn track_calls_without_a_video() {
    let e = Engine::new().unwrap();
    let (audio, sel) = e.audio_tracks().expect("audio list");
    assert!(audio.is_empty() && sel.is_none(), "nothing open: no audio tracks");
    let subs = e.subtitle_tracks().expect("subtitle list");
    assert!(subs.tracks.is_empty() && subs.selected.is_none());
    e.select_subtitle(None).expect("subtitles off is always allowed");
    assert!(matches!(e.select_subtitle(Some(3)), Err(Error::Arg)), "index past the list is refused");
    e.set_subtitle_language("ja").expect("language");
    e.set_subtitle_view(1.25, true, 20).expect("view");
    assert!(matches!(e.set_subtitle_offset(500), Err(Error::Rejected)), "no selected track to delay");
    let after = e.subtitle_tracks().unwrap();
    assert!(after.revision > subs.revision, "selecting Off bumps the revision");
    e.subtitle_tick().expect("tick with no video window is a no-op");
}

#[test]
fn several_engines_come_and_go() {
    for _ in 0..3 {
        let e = Engine::new().unwrap();
        assert_eq!(e.snapshot().unwrap().transport, Transport::Empty);
    }
}
