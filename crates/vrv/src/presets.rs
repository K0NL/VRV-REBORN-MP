//! Veyra's setting codes (EnhancementSettings.h), VRV's presets, and the
//! enhancement drawer's controls mapped onto `player::Settings`.
use player::{AaMethod, FgBackend, Settings, SrTarget};

pub struct Family {
    pub id: &'static str,
    pub label: &'static str,
    /// videoSrQuality code for Low / Medium / High / Ultra.
    pub tiers: [u32; 4],
}

pub const FAMILIES: [Family; 7] = [
    Family { id: "standard", label: "RTX Video SR · Standard", tiers: [1, 2, 3, 4] },
    Family { id: "highbitrate", label: "RTX Video SR · High bitrate", tiers: [16, 17, 18, 19] },
    Family { id: "streaming", label: "RTX Video SR · Streaming", tiers: [21, 21, 23, 23] },
    Family { id: "dlss", label: "DLSS SR", tiers: [0, 0, 0, 0] },
    Family { id: "nis", label: "NVIDIA NIS", tiers: [24, 24, 24, 24] },
    Family { id: "fsr", label: "AMD FSR", tiers: [5, 5, 5, 5] },
    // Veyra 2.2.3 (videoSrQualityFor(Deblur, tier) = 11 + tier): sharpens at
    // the video's own size. Runs alone (no target size, Smart SR or second SR)
    // and needs NVIDIA's RTX Video SR 1.8.3 (vfg\nvngx_vsr.dll).
    Family { id: "deblur", label: "RTX Video SR · 1:1 Deblur", tiers: [12, 13, 14, 15] },
];
/// FAMILIES index of 1:1 Deblur, the last one: the second SR of a double SR
/// lists the families before it (Veyra never runs Deblur as a second SR).
pub const DEBLUR: usize = 6;
pub const TIER_NAMES: [&str; 4] = ["Low", "Medium", "High", "Ultra"];

/// videoSrQuality -> (family index, tier).
pub fn family_of(q: u32) -> (usize, usize) {
    match q {
        1..=4 => (0, (q - 1) as usize),
        16..=19 => (1, (q - 16) as usize),
        21 => (2, 1),
        23 => (2, 3),
        0 => (3, 0),
        24 => (4, 0),
        5 => (5, 0),
        12..=15 => (DEBLUR, (q - 12) as usize),
        _ => (0, 1),
    }
}
pub fn code(family: usize, tier: usize) -> u32 {
    FAMILIES[family.min(FAMILIES.len() - 1)].tiers[tier.min(3)]
}
pub fn has_tiers(family: usize) -> bool {
    family <= 2 || family == DEBLUR
}
pub fn is_deblur(q: u32) -> bool {
    (12..=15).contains(&q)
}
/// RTX Video SR at a target size (Standard, High bitrate, Streaming): what
/// the strength slider acts on (Veyra shows it for these, not for Deblur).
pub fn scales_with_rtx_vsr(q: u32) -> bool {
    matches!(q, 1..=4 | 16..=19 | 21 | 23)
}
/// NVIDIA NIS (its sharpness slider), as the first SR or the second.
pub const NIS: u32 = 24;

pub const TARGETS: [(SrTarget, &str, &str); 6] = [
    (SrTarget::Qhd, "Qhd", "2K"),
    (SrTarget::Uhd4K, "Uhd4K", "4K"),
    (SrTarget::Uhd5K, "Uhd5K", "5K"),
    (SrTarget::Uhd6K, "Uhd6K", "6K"),
    (SrTarget::Uhd7K, "Uhd7K", "7K"),
    (SrTarget::Uhd8K, "Uhd8K", "8K"),
];
pub fn target_id(t: SrTarget) -> &'static str {
    TARGETS.iter().find(|x| x.0 == t).map(|x| x.1).unwrap_or("Uhd4K")
}
pub fn target_from(id: &str) -> SrTarget {
    TARGETS.iter().find(|x| x.1 == id).map(|x| x.0).unwrap_or(SrTarget::Uhd4K)
}

pub const PRESCALES: [(u32, &str); 5] = [(0, "Off"), (1, "720p"), (2, "900p"), (3, "1080p"), (4, "1440p")];
/// Frame generation methods: backend, label, highest multiplier.
pub const FG_METHODS: [(FgBackend, &str, u32); 4] = [
    (FgBackend::Vfg, "NVIDIA VFG", 8),
    (FgBackend::Dlss, "DLSS Frame Generation", 6),
    (FgBackend::XeSS, "Intel XeSS FG", 4),
    (FgBackend::Fsr, "AMD FSR FG", 2),
];
pub fn fg_method(b: FgBackend) -> usize {
    FG_METHODS.iter().position(|m| m.0 == b).unwrap_or(0)
}
pub fn fg_short(b: FgBackend) -> &'static str {
    match b {
        FgBackend::Vfg => "VFG",
        FgBackend::Dlss => "DLSS FG",
        FgBackend::XeSS => "XeSS FG",
        FgBackend::Fsr => "FSR FG",
        _ => "FG",
    }
}
pub fn fg_name(b: FgBackend) -> &'static str {
    FG_METHODS.iter().find(|m| m.0 == b).map(|m| m.1).unwrap_or("FG")
}
pub const VFG_QUALITIES: [(u32, &str); 6] =
    [(0, "Low"), (1, "Medium"), (2, "High"), (3, "Mixed · High + Medium"), (4, "Mixed · High + Low"), (5, "Mixed · Medium + Low")];
/// The size VFG's Medium model estimates motion at (Veyra vfgFlowResolution,
/// short edge; NVIDIA's FGX_LARGE_FLOW_RESOLUTION). Veyra shows it for the
/// tiers that run Medium (1, 3 and 5).
pub const VFG_FLOW: [(u32, &str); 4] = [(540, "540p"), (720, "720p"), (864, "864p"), (1080, "1080p")];
/// The High model's, lowered to save GPU time (vfgHighFlowResolution, a patch
/// Veyra calls experimental). Veyra offers these three, for High (2) only.
pub const VFG_HIGH_FLOW: [(u32, &str); 3] = [(540, "540p"), (480, "480p"), (448, "448p")];
pub fn vfg_medium_flow_applies(vfg_quality: u32) -> bool {
    matches!(vfg_quality, 1 | 3 | 5)
}
pub fn vfg_high_flow_applies(vfg_quality: u32) -> bool {
    vfg_quality == 2
}
pub const FLOW: [(u32, &str); 3] = [(0, "Performance"), (1, "Balanced"), (2, "Quality")];
pub const CONTENT: [(u32, &str); 2] = [(0, "Keep the file’s timing"), (1, "Automatic duplicate removal")];
pub const HUD: [(u32, &str); 3] = [(0, "Off"), (1, "Centre"), (2, "Regions")];
pub const SYNC: [(u32, &str); 3] = [(0, "Automatic"), (1, "Manual"), (2, "Off")];
pub const SUB_LANGS: [(&str, &str); 11] = [
    ("en", "English"), ("ja", "Japanese"), ("es", "Spanish"), ("fr", "French"), ("de", "German"), ("pt", "Portuguese"),
    ("it", "Italian"), ("ru", "Russian"), ("zh", "Chinese"), ("ko", "Korean"), ("ar", "Arabic"),
];

/// Anti-aliasing methods (Veyra AntiAliasMethod order).
pub const AA_METHODS: [(AaMethod, &str); 4] =
    [(AaMethod::Fxaa, "FXAA"), (AaMethod::Smaa, "SMAA"), (AaMethod::Mlaa, "MLAA"), (AaMethod::Dlaa, "DLAA (NVIDIA RTX)")];
pub fn aa_method_index(m: AaMethod) -> usize {
    AA_METHODS.iter().position(|x| x.0 == m).unwrap_or(1)
}
/// Quality tiers of a method (FXAA presets 3/4/5, SMAA low..ultra); MLAA/DLAA have none.
pub fn aa_qualities(m: AaMethod) -> &'static [&'static str] {
    match m {
        AaMethod::Fxaa => &["Medium", "High", "Ultra"],
        AaMethod::Smaa => &["Low", "Medium", "High", "Ultra"],
        _ => &[],
    }
}
pub const AA_TEMPORAL: [(u32, &str); 3] = [(0, "Off"), (1, "T2x"), (2, "4x")];
/// Debanding strengths (the bridge maps each to threshold, range and grain).
pub const DEBAND: [(u32, &str); 3] = [(1, "Low"), (2, "Medium"), (3, "High")];

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub apply: fn(&Settings) -> Settings,
}

pub const PRESETS: [Preset; 5] = [
    Preset {
        id: "off",
        label: "Off",
        apply: |s| Settings { sr: false, dual_sr: None, denoise: None, video_hdr: false, multiplier: 1, smart_sr: false, ..s.clone() },
    },
    // Your Veyra settings: RTX VSR High bitrate Ultra -> 1440p -> NIS 4K,
    // denoise, RTX HDR, VFG 4X.
    Preset {
        id: "parity",
        label: "Veyra parity",
        apply: |s| Settings {
            denoise: Some((0.2, 0.6)),
            sr: true,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 19,
            dual_sr: Some((SrTarget::Uhd4K, 24)),
            sr_prescale: 4,
            smart_sr: false,
            video_hdr: true,
            fg_backend: FgBackend::Vfg,
            multiplier: 4,
            vfg_quality: 1,
            fg_adaptive: true,
            pacing_repair: true,
            flow_quality: 2,
            content_rate: 1,
            ..s.clone()
        },
    },
    // VFG 6X: 24 fps -> 144 fps. VFG Medium, not High: measured 2026-11-28 on
    // the RTX 5070 at 3840x2160, High overloaded even at 4X on 24 fps (Veyra
    // fell back to 2X = 48 fps); Medium ran 2X-5X with no overload.
    Preset {
        id: "anime144",
        label: "Anime 144",
        apply: |s| Settings {
            denoise: Some((0.15, 0.5)),
            sr: true,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 19,
            dual_sr: None,
            sr_prescale: 0,
            fg_backend: FgBackend::Vfg,
            multiplier: 6,
            vfg_quality: 1,
            fg_adaptive: false,
            pacing_repair: false,
            content_rate: 0,
            subtitle_hold: true,
            ..s.clone()
        },
    },
    // Upscaling only: RTX Video SR High bitrate Ultra, light denoise.
    Preset {
        id: "crisp",
        label: "Crisp",
        apply: |s| Settings {
            denoise: Some((0.15, 0.5)),
            sr: true,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 19,
            dual_sr: None,
            sr_prescale: 0,
            multiplier: 1,
            ..s.clone()
        },
    },
    // RTX Video SR Standard Ultra + DLSS Frame Generation 4X (optical flow).
    Preset {
        id: "dlssfg",
        label: "DLSS FG 4X",
        apply: |s| Settings {
            sr: true,
            video_sr_quality: 4,
            dual_sr: None,
            sr_prescale: 0,
            fg_backend: FgBackend::Dlss,
            multiplier: 4,
            flow_quality: 2,
            fg_motion_refine: true,
            ..s.clone()
        },
    },
];

/// Settings equal, with the engine's 32-bit floats compared to 4 decimals.
pub fn same(a: &Settings, b: &Settings) -> bool {
    let r = |v: f32| (v * 10_000.0).round() as i64;
    let den = |s: &Settings| s.denoise.map(|(l, c)| (r(l), r(c)));
    let norm = |s: &Settings| Settings { denoise: None, ..s.clone() };
    den(a) == den(b) && norm(a) == norm(b)
}

pub fn current_preset(s: &Settings) -> Option<usize> {
    PRESETS.iter().position(|p| same(&(p.apply)(s), s))
}

/// A drawer control changed. Returns the new settings for setting fields
/// (None for controls that aren't engine settings).
pub fn apply_bool(s: &Settings, id: &str, on: bool) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        "fSr" => n.sr = on,
        "fSmart" => {
            n.smart_sr = on;
            // Smart SR exists for the Standard family only.
            if on && family_of(s.video_sr_quality).0 != 0 {
                n.video_sr_quality = 4;
            }
        }
        "fDual" => {
            n.dual_sr = on.then_some((SrTarget::Uhd4K, 24));
            n.sr_prescale = if on { 4 } else { 0 };
            n.sr = s.sr || on;
        }
        "fDen" => n.denoise = on.then_some((0.2, 0.6)),
        "fNr" => n.nr = on,
        "fHdr" => n.video_hdr = on,
        "fFg" => n.multiplier = if on { if s.multiplier > 1 { s.multiplier.clamp(2, 4) } else { 4 } } else { 1 },
        "fAdaptive" => n.fg_adaptive = on,
        "fPacing" => n.pacing_repair = on,
        "fRefine" => n.fg_motion_refine = on,
        "fSubHold" => n.subtitle_hold = on,
        "fAa" => n.anti_alias.enabled = on,
        "fDeband" => n.deband = if on { 2 } else { 0 },
        "fEdgeRepair" => n.fg_border_guard = on,
        "fAntiFlicker" => n.fg_anti_flicker = on,
        _ => return None,
    }
    Some(n)
}

pub fn apply_str(s: &Settings, id: &str, v: &str) -> Option<Settings> {
    let mut n = s.clone();
    let num = || v.parse::<u32>().ok();
    match id {
        "fSrTier" => n.video_sr_quality = code(family_of(s.video_sr_quality).0, num()? as usize),
        "fSrTarget" => n.sr_target = target_from(v),
        "fPrescale" => n.sr_prescale = num()?,
        "fDualTarget" => n.dual_sr = Some((target_from(v), s.dual_sr?.1)),
        "fMult" => n.multiplier = num()?,
        "fFlow" => n.flow_quality = num()?,
        "fHud" => n.hud_protect = num()?,
        "fSync" => n.audio_sync = num()?,
        "fAaQuality" => n.anti_alias.quality = num()?.min(aa_qualities(s.anti_alias.method).len().saturating_sub(1) as u32),
        "fAaTemporal" => n.anti_alias.temporal = num()?.min(2),
        "fDebandLevel" => n.deband = num()?.clamp(1, 3),
        // Only the sizes Veyra accepts (anything else would be refused).
        "fVfgFlow" => n.vfg_flow_resolution = VFG_FLOW.iter().map(|f| f.0).find(|&r| Some(r) == num())?,
        "fVfgHighFlow" => n.vfg_high_flow_resolution = VFG_HIGH_FLOW.iter().map(|f| f.0).find(|&r| Some(r) == num())?,
        _ => return None,
    }
    Some(n)
}

pub fn apply_index(s: &Settings, id: &str, i: usize) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        "fSrFam" => {
            let fam = i.min(FAMILIES.len() - 1);
            let tier = family_of(s.video_sr_quality).1;
            n.video_sr_quality = code(fam, if has_tiers(fam) { tier } else { 0 });
            n.smart_sr = fam == 0 && s.smart_sr;
        }
        "fDualFam" if i < DEBLUR => n.dual_sr = Some((s.dual_sr?.0, code(i, 3))),
        "fFgMethod" => {
            let (backend, _, max) = *FG_METHODS.get(i)?;
            n.fg_backend = backend;
            n.multiplier = if s.multiplier > 1 { s.multiplier.min(max) } else { 1 };
        }
        "fVfgQ" => n.vfg_quality = VFG_QUALITIES.get(i)?.0,
        "fContent" => n.content_rate = CONTENT.get(i)?.0,
        "fAaMethod" => {
            let m = AA_METHODS.get(i)?.0;
            n.anti_alias.method = m;
            // Each method has its own tier list; MLAA and DLAA have none, and
            // temporal accumulation exists for SMAA only.
            n.anti_alias.quality = match m {
                AaMethod::Fxaa => s.anti_alias.quality.min(2),
                AaMethod::Smaa => if s.anti_alias.method == AaMethod::Smaa { s.anti_alias.quality } else { 2 },
                _ => 0,
            };
            if m != AaMethod::Smaa {
                n.anti_alias.temporal = 0;
            }
        }
        _ => return None,
    }
    Some(n)
}

pub fn apply_num(s: &Settings, id: &str, v: f32) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        "fLuma" => n.denoise = Some((v / 100.0, s.denoise?.1)),
        "fChroma" => n.denoise = Some((s.denoise?.0, v / 100.0)),
        "fOffset" => n.audio_offset_ms = v.round() as i32,
        "fAaThreshold" => n.anti_alias.mlaa_threshold = (v / 100.0).clamp(0.02, 0.30),
        "fAaStrength" => n.anti_alias.mlaa_strength = (v / 100.0).clamp(0.0, 1.0),
        "fVsrStrength" => n.vsr_strength = v.round().clamp(0.0, 100.0) as u32,
        "fNisSharp" => n.nis_sharpness = v.round().clamp(0.0, 100.0) as u32,
        _ => return None,
    }
    Some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Settings {
        Settings {
            sr: false,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 2,
            dlss_sr_model: 0,
            dual_sr: None,
            sr_prescale: 0,
            smart_sr: false,
            denoise: None,
            nr: false,
            video_hdr: false,
            fg_backend: FgBackend::Vfg,
            multiplier: 1,
            vfg_quality: 1,
            fg_adaptive: false,
            pacing_repair: false,
            flow_quality: 1,
            fg_motion_refine: false,
            content_rate: 0,
            subtitle_hold: false,
            hud_protect: 0,
            audio_sync: 0,
            audio_offset_ms: 0,
            anti_alias: Default::default(),
            deband: 0,
            vsr_strength: player::DEFAULT_VSR_STRENGTH,
            nis_sharpness: player::DEFAULT_NIS_SHARPNESS,
            vfg_flow_resolution: player::DEFAULT_FLOW_RESOLUTION,
            vfg_high_flow_resolution: player::DEFAULT_FLOW_RESOLUTION,
            fg_border_guard: false,
            fg_anti_flicker: false,
        }
    }

    #[test]
    fn aa_method_change_keeps_valid_quality() {
        let mut s = base();
        s.anti_alias.method = AaMethod::Smaa;
        s.anti_alias.quality = 3;
        s.anti_alias.temporal = 2;
        let f = apply_index(&s, "fAaMethod", 0).unwrap();
        assert_eq!((f.anti_alias.method, f.anti_alias.quality, f.anti_alias.temporal), (AaMethod::Fxaa, 2, 0));
        let d = apply_index(&f, "fAaMethod", 3).unwrap();
        assert_eq!((d.anti_alias.method, d.anti_alias.quality), (AaMethod::Dlaa, 0));
        let back = apply_index(&d, "fAaMethod", 1).unwrap();
        assert_eq!(back.anti_alias.quality, 2);
        assert_eq!(apply_str(&back, "fAaQuality", "9").unwrap().anti_alias.quality, 3);
    }

    #[test]
    fn families_round_trip() {
        for (f, fam) in FAMILIES.iter().enumerate() {
            for t in 0..4 {
                let q = fam.tiers[t];
                let (f2, t2) = family_of(q);
                assert_eq!(f2, f, "code {q}");
                assert_eq!(code(f2, t2), q);
            }
        }
    }

    #[test]
    fn presets_are_recognised() {
        for (i, p) in PRESETS.iter().enumerate() {
            let s = (p.apply)(&base());
            assert_eq!(current_preset(&s), Some(i), "{}", p.id);
        }
        // Engine floats: 0.2 stored as f32 still matches.
        let mut s = (PRESETS[1].apply)(&base());
        s.denoise = Some((0.200_000_003, 0.6));
        assert_eq!(current_preset(&s), Some(1));
    }

    #[test]
    fn method_change_caps_multiplier() {
        let s = Settings { multiplier: 8, ..base() };
        let n = apply_index(&s, "fFgMethod", 1).unwrap();
        assert_eq!((n.fg_backend, n.multiplier), (FgBackend::Dlss, 6));
        let off = Settings { multiplier: 1, ..base() };
        assert_eq!(apply_index(&off, "fFgMethod", 3).unwrap().multiplier, 1);
    }

    #[test]
    fn smart_sr_moves_to_standard() {
        let s = Settings { video_sr_quality: 19, ..base() };
        let n = apply_bool(&s, "fSmart", true).unwrap();
        assert_eq!((n.smart_sr, n.video_sr_quality), (true, 4));
    }

    /// Veyra 2.2.3's controls: the codes and sizes it accepts, nothing else.
    #[test]
    fn veyra_223_controls() {
        // 1:1 Deblur: Low..Ultra = 12..15, kept when the tier changes.
        let d = apply_index(&Settings { video_sr_quality: 3, smart_sr: true, ..base() }, "fSrFam", DEBLUR).unwrap();
        assert_eq!((d.video_sr_quality, d.smart_sr), (14, false));
        assert!(is_deblur(d.video_sr_quality) && has_tiers(DEBLUR));
        assert_eq!(apply_str(&d, "fSrTier", "3").unwrap().video_sr_quality, 15);
        assert!(!scales_with_rtx_vsr(15) && scales_with_rtx_vsr(19) && scales_with_rtx_vsr(1));
        // Never a second SR.
        let dual = Settings { dual_sr: Some((SrTarget::Uhd4K, 24)), ..base() };
        assert_eq!(apply_index(&dual, "fDualFam", DEBLUR), None);
        assert_eq!(apply_index(&dual, "fDualFam", 1).unwrap().dual_sr, Some((SrTarget::Uhd4K, 19)));
        // VFG motion sizes: only Veyra's lists.
        assert_eq!(apply_str(&base(), "fVfgFlow", "864").unwrap().vfg_flow_resolution, 864);
        assert_eq!(apply_str(&base(), "fVfgFlow", "600"), None);
        assert_eq!(apply_str(&base(), "fVfgFlow", "480"), None);
        assert_eq!(apply_str(&base(), "fVfgHighFlow", "448").unwrap().vfg_high_flow_resolution, 448);
        assert_eq!(apply_str(&base(), "fVfgHighFlow", "384"), None);
        assert_eq!(apply_str(&base(), "fVfgHighFlow", "720"), None);
        assert!((1..=5).all(|q| vfg_medium_flow_applies(q) == matches!(q, 1 | 3 | 5)));
        assert!(vfg_high_flow_applies(2) && !vfg_high_flow_applies(3));
        // Sliders stay in 0..=100.
        assert_eq!(apply_num(&base(), "fVsrStrength", 62.6).unwrap().vsr_strength, 63);
        assert_eq!(apply_num(&base(), "fVsrStrength", 140.0).unwrap().vsr_strength, 100);
        assert_eq!(apply_num(&base(), "fNisSharp", -3.0).unwrap().nis_sharpness, 0);
        let g = apply_bool(&apply_bool(&base(), "fEdgeRepair", true).unwrap(), "fAntiFlicker", true).unwrap();
        assert!(g.fg_border_guard && g.fg_anti_flicker);
        // Presets leave them as they are, and still recognise themselves.
        let tuned = Settings { vsr_strength: 60, nis_sharpness: 40, vfg_flow_resolution: 720, ..g };
        for (i, p) in PRESETS.iter().enumerate() {
            let s = (p.apply)(&tuned);
            assert_eq!((s.vsr_strength, s.vfg_flow_resolution, s.fg_border_guard, current_preset(&s)), (60, 720, true, Some(i)), "{}", p.id);
        }
    }

    #[test]
    fn deband_levels() {
        let on = apply_bool(&base(), "fDeband", true).unwrap();
        assert_eq!(on.deband, 2);
        assert_eq!(apply_str(&on, "fDebandLevel", "3").unwrap().deband, 3);
        assert_eq!(apply_str(&on, "fDebandLevel", "9").unwrap().deband, 3);
        assert_eq!(apply_bool(&on, "fDeband", false).unwrap().deband, 0);
        // Presets leave debanding as it is, and still recognise themselves.
        for (i, p) in PRESETS.iter().enumerate() {
            let s = (p.apply)(&on);
            assert_eq!((s.deband, current_preset(&s)), (2, Some(i)), "{}", p.id);
        }
    }
}
