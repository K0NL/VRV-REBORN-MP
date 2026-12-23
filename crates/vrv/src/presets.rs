//! What can be done to the picture: the codes the settings are saved with,
//! VRV's presets, and the controls of the Enhance panel, mapped onto
//! `player::Settings`. The codes for RTX Video SR are NVIDIA's own quality
//! levels.
use player::{FgBackend, Settings, SrTarget};

pub struct Family {
    pub id: &'static str,
    pub label: &'static str,
    /// `video_sr_quality` for Low / Medium / High / Ultra.
    pub tiers: [u32; 4],
}

/// The upscalers, as they're listed.
pub const FAMILIES: [Family; 6] = [
    Family { id: "standard", label: "RTX Video SR · Standard", tiers: [1, 2, 3, 4] },
    Family { id: "highbitrate", label: "RTX Video SR · High bitrate", tiers: [16, 17, 18, 19] },
    Family { id: "streaming", label: "RTX Video SR · Streaming", tiers: [21, 21, 23, 23] },
    // Sharpens at the video's own size, so it has no target size.
    Family { id: "deblur", label: "RTX Video SR · 1:1 Deblur", tiers: [12, 13, 14, 15] },
    Family { id: "dlss", label: "DLSS SR", tiers: [0; 4] },
    Family { id: "own", label: "VRV’s own · any graphics card", tiers: [OWN; 4] },
];
const DEBLUR: usize = 3;
pub const TIER_NAMES: [&str; 4] = ["Low", "Medium", "High", "Ultra"];
/// VRV's own upscaling, and as a second one: sharpening. Until 2026.12.22 the
/// number stood for NVIDIA's Image Scaling, which VRV's own replaces.
pub const OWN: u32 = 24;

/// `video_sr_quality` -> (family, tier).
pub fn family_of(q: u32) -> (usize, usize) {
    match q {
        1..=4 => (0, q as usize - 1),
        16..=19 => (1, q as usize - 16),
        21 => (2, 1),
        23 => (2, 3),
        12..=15 => (DEBLUR, q as usize - 12),
        0 => (4, 0),
        OWN => (5, 0),
        _ => (0, 1),
    }
}

pub fn code(family: usize, tier: usize) -> u32 {
    FAMILIES[family.min(FAMILIES.len() - 1)].tiers[tier.min(3)]
}

pub fn has_tiers(family: usize) -> bool {
    family <= DEBLUR
}

pub fn is_deblur(q: u32) -> bool {
    family_of(q).0 == DEBLUR
}

/// RTX Video SR to a larger size: what the strength slider acts on.
pub fn has_strength(q: u32) -> bool {
    family_of(q).0 < DEBLUR
}

pub const TARGETS: [(SrTarget, &str, &str); 2] = [(SrTarget::Qhd, "Qhd", "2K"), (SrTarget::Uhd4K, "Uhd4K", "4K")];

pub fn target_id(t: SrTarget) -> &'static str {
    TARGETS.iter().find(|x| x.0 == t).map_or("Uhd4K", |x| x.1)
}

/// Frame generation: the method, its name, a short one, and how far it goes.
pub const FG_METHODS: [(FgBackend, &str, &str, u32); 2] = [(FgBackend::Vfg, "NVIDIA VFG", "VFG", 8), (FgBackend::Dlss, "DLSS Frame Generation", "DLSS FG", 6)];

pub fn fg_method(b: FgBackend) -> usize {
    FG_METHODS.iter().position(|m| m.0 == b).unwrap_or(0)
}

pub const VFG_QUALITIES: [(u32, &str); 3] = [(0, "Low"), (1, "Medium"), (2, "High")];
/// Strengths of the denoising and the debanding.
pub const LEVELS: [(u32, &str); 3] = [(1, "Low"), (2, "Medium"), (3, "High")];
pub const SUB_LANGS: [(&str, &str); 11] = [
    ("en", "English"),
    ("ja", "Japanese"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("pt", "Portuguese"),
    ("it", "Italian"),
    ("ru", "Russian"),
    ("zh", "Chinese"),
    ("ko", "Korean"),
    ("ar", "Arabic"),
];

/// Denoising is saved as two numbers, for brightness and for colour; each
/// level stands for these.
fn denoise_values(level: u32) -> (f32, f32) {
    match level {
        1 => (0.2, 0.6),
        2 => (0.5, 0.8),
        _ => (0.8, 1.0),
    }
}

pub fn denoise_level(d: (f32, f32)) -> u32 {
    if d.0 <= 0.3 {
        1
    } else if d.0 <= 0.6 {
        2
    } else {
        3
    }
}

/// Settings as VRV offers them. Those saved by VRV up to 2026.12.22 may ask
/// for things that went with its former engine: they're off, and what has a
/// near relative becomes that.
pub fn offered(s: &Settings) -> Settings {
    let mut n = s.clone();
    (n.smart_sr, n.nr, n.anti_alias.enabled) = (false, false, false);
    // 5 was AMD's upscaler.
    if n.video_sr_quality == 5 {
        n.video_sr_quality = OWN;
    }
    n.dual_sr = s.dual_sr.filter(|d| d.1 == OWN);
    if n.sr_target != SrTarget::Qhd {
        n.sr_target = SrTarget::Uhd4K;
    }
    if !FG_METHODS.iter().any(|m| m.0 == s.fg_backend) {
        (n.fg_backend, n.multiplier) = (FgBackend::Vfg, 1);
    }
    // Two qualities of VFG in turns.
    if n.vfg_quality > 2 {
        n.vfg_quality = 1;
    }
    n
}

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub apply: fn(&Settings) -> Settings,
}

pub const PRESETS: [Preset; 5] = [
    Preset { id: "off", label: "Off", apply: |s| Settings { sr: false, dual_sr: None, denoise: None, video_hdr: false, multiplier: 1, ..s.clone() } },
    Preset {
        id: "everything",
        label: "Everything",
        apply: |s| Settings {
            denoise: Some((0.2, 0.6)),
            sr: true,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 19,
            dual_sr: Some((SrTarget::Uhd4K, OWN)),
            video_hdr: true,
            fg_backend: FgBackend::Vfg,
            multiplier: 4,
            vfg_quality: 1,
            ..s.clone()
        },
    },
    // 24 FPS become 144.
    Preset {
        id: "anime144",
        label: "Anime 144",
        apply: |s| Settings {
            denoise: Some((0.15, 0.5)),
            sr: true,
            sr_target: SrTarget::Uhd4K,
            video_sr_quality: 19,
            dual_sr: None,
            fg_backend: FgBackend::Vfg,
            multiplier: 6,
            vfg_quality: 1,
            ..s.clone()
        },
    },
    // Upscaling only, with light denoising.
    Preset { id: "crisp", label: "Crisp", apply: |s| Settings { denoise: Some((0.15, 0.5)), sr: true, sr_target: SrTarget::Uhd4K, video_sr_quality: 19, dual_sr: None, multiplier: 1, ..s.clone() } },
    Preset { id: "dlssfg", label: "DLSS FG 4X", apply: |s| Settings { sr: true, video_sr_quality: 4, dual_sr: None, fg_backend: FgBackend::Dlss, multiplier: 4, ..s.clone() } },
];

/// The same, with 32-bit numbers compared to four digits.
pub fn same(a: &Settings, b: &Settings) -> bool {
    let round = |s: &Settings| s.denoise.map(|(l, c)| ((l * 10_000.0).round() as i64, (c * 10_000.0).round() as i64));
    let rest = |s: &Settings| Settings { denoise: None, ..s.clone() };
    round(a) == round(b) && rest(a) == rest(b)
}

pub fn current_preset(s: &Settings) -> Option<usize> {
    PRESETS.iter().position(|p| same(&(p.apply)(s), s))
}

/// A switch of the panel. None: it isn't one of the picture's.
pub fn apply_bool(s: &Settings, id: &str, on: bool) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        "fSr" => n.sr = on,
        "fSharp" => {
            n.dual_sr = on.then_some((SrTarget::Uhd4K, OWN));
            n.sr = s.sr || on;
        }
        "fDen" => n.denoise = on.then_some(denoise_values(1)),
        "fHdr" => n.video_hdr = on,
        "fFg" => {
            n.multiplier = if !on {
                1
            } else if s.multiplier > 1 {
                s.multiplier
            } else {
                4
            }
        }
        "fDeband" => n.deband = if on { 2 } else { 0 },
        _ => return None,
    }
    Some(n)
}

pub fn apply_str(s: &Settings, id: &str, v: &str) -> Option<Settings> {
    let mut n = s.clone();
    let num = || v.parse::<u32>().ok();
    match id {
        "fSrTier" => n.video_sr_quality = code(family_of(s.video_sr_quality).0, num()? as usize),
        "fSrTarget" => n.sr_target = TARGETS.iter().find(|x| x.1 == v)?.0,
        "fDenLevel" => n.denoise = Some(denoise_values(num()?)),
        "fMult" => n.multiplier = num()?.clamp(1, FG_METHODS[fg_method(s.fg_backend)].3),
        "fDebandLevel" => n.deband = num()?.clamp(1, 3),
        _ => return None,
    }
    Some(n)
}

pub fn apply_index(s: &Settings, id: &str, i: usize) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        "fSrFam" => n.video_sr_quality = code(i, family_of(s.video_sr_quality).1),
        "fFgMethod" => {
            let (backend, .., most) = *FG_METHODS.get(i)?;
            (n.fg_backend, n.multiplier) = (backend, s.multiplier.clamp(1, most));
        }
        "fVfgQ" => n.vfg_quality = VFG_QUALITIES.get(i)?.0,
        _ => return None,
    }
    Some(n)
}

pub fn apply_num(s: &Settings, id: &str, v: f32) -> Option<Settings> {
    let mut n = s.clone();
    match id {
        // 1: moved by hand.
        "fOffset" => (n.audio_sync, n.audio_offset_ms) = (1, v.round() as i32),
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
        Settings { video_sr_quality: 2, fg_backend: FgBackend::Vfg, ..Default::default() }
    }

    #[test]
    fn families_there_and_back() {
        for (f, family) in FAMILIES.iter().enumerate() {
            assert_eq!(family_of(apply_index(&base(), "fSrFam", f).unwrap().video_sr_quality).0, f, "{}", family.id);
            for q in family.tiers {
                let (f2, tier) = family_of(q);
                assert_eq!((f2, code(f2, tier)), (f, q));
            }
        }
        assert_eq!(FAMILIES[DEBLUR].id, "deblur");
        assert_eq!([4, 19, 23, 15, 0, OWN].map(has_strength), [true, true, true, false, false, false]);
        assert_eq!([15, 11, 16].map(is_deblur), [true, false, false]);
        // The tier stays when the family changes.
        let d = apply_index(&Settings { video_sr_quality: 3, ..base() }, "fSrFam", DEBLUR).unwrap();
        assert_eq!((d.video_sr_quality, apply_str(&d, "fSrTier", "3").unwrap().video_sr_quality), (14, 15));
    }

    #[test]
    fn presets_are_recognised() {
        for (i, p) in PRESETS.iter().enumerate() {
            // Whatever else is set.
            for from in [base(), Settings { vsr_strength: 60, nis_sharpness: 40, deband: 3, audio_sync: 1, audio_offset_ms: 40, ..base() }] {
                let s = (p.apply)(&from);
                assert_eq!((current_preset(&s), s.vsr_strength, s.deband), (Some(i), from.vsr_strength, from.deband), "{}", p.id);
                assert!(same(&offered(&s), &s) && s.validate().is_ok(), "{}: only what there is", p.id);
            }
        }
        // As a 32-bit number, 0.2 is still 0.2.
        let s = Settings { denoise: Some((0.200_000_003, 0.6)), ..(PRESETS[1].apply)(&base()) };
        assert_eq!(current_preset(&s), Some(1));
    }

    /// Settings as earlier versions of VRV saved them.
    #[test]
    fn what_was_saved_before() {
        let old = Settings {
            sr: true,
            video_sr_quality: 5,
            sr_target: SrTarget::Uhd8K,
            fg_backend: FgBackend::XeSS,
            multiplier: 4,
            vfg_quality: 4,
            nr: true,
            smart_sr: true,
            dual_sr: Some((SrTarget::Uhd4K, 19)),
            anti_alias: player::AntiAlias { enabled: true, ..Default::default() },
            ..base()
        };
        let n = offered(&old);
        assert_eq!((n.sr, n.video_sr_quality, n.sr_target, n.fg_backend, n.multiplier, n.vfg_quality), (true, OWN, SrTarget::Uhd4K, FgBackend::Vfg, 1, 1));
        assert_eq!((n.nr, n.smart_sr, n.dual_sr, n.anti_alias.enabled), (false, false, None, false));
        // The preset that was called "Veyra parity" is "Everything" now, and
        // those with VFG stay what they were.
        let parity = Settings { dual_sr: Some((SrTarget::Uhd4K, 24)), sr_prescale: 4, fg_adaptive: true, pacing_repair: true, flow_quality: 2, content_rate: 1, ..(PRESETS[1].apply)(&base()) };
        assert_eq!(current_preset(&offered(&parity)), Some(1));
        let anime = Settings { subtitle_hold: true, multiplier: 5, ..(PRESETS[2].apply)(&base()) };
        assert_eq!((offered(&anime) == anime, current_preset(&anime)), (true, None));
        assert_eq!(current_preset(&Settings { multiplier: 6, ..anime }), Some(2));
    }

    #[test]
    fn the_panels_controls() {
        let on = |id| apply_bool(&base(), id, true).unwrap();
        assert_eq!((on("fSr").sr, on("fHdr").video_hdr, on("fFg").multiplier, on("fDeband").deband), (true, true, 4, 2));
        assert_eq!((on("fSharp").sr, on("fSharp").dual_sr, on("fDen").denoise.map(denoise_level)), (true, Some((SrTarget::Uhd4K, OWN)), Some(1)));
        assert_eq!(apply_bool(&Settings { multiplier: 6, ..base() }, "fFg", true).unwrap().multiplier, 6);
        assert_eq!(apply_bool(&Settings { multiplier: 6, ..base() }, "fFg", false).unwrap().multiplier, 1);
        assert_eq!(apply_bool(&base(), "fMute", true), None);
        for level in 1..=3 {
            assert_eq!(apply_str(&base(), "fDenLevel", &level.to_string()).unwrap().denoise.map(denoise_level), Some(level));
        }
        // 8X with VFG; DLSS goes to 6X.
        let eight = apply_str(&base(), "fMult", "8").unwrap();
        let dlss = apply_index(&eight, "fFgMethod", 1).unwrap();
        assert_eq!((eight.multiplier, dlss.fg_backend, dlss.multiplier, apply_str(&dlss, "fMult", "8").unwrap().multiplier), (8, FgBackend::Dlss, 6, 6));
        assert_eq!(apply_index(&base(), "fFgMethod", 1).unwrap().multiplier, 1, "off stays off");
        assert_eq!((apply_str(&base(), "fSrTarget", "Qhd").unwrap().sr_target, apply_str(&base(), "fSrTarget", "Uhd8K")), (SrTarget::Qhd, None));
        assert_eq!((apply_str(&base(), "fDebandLevel", "9").unwrap().deband, apply_index(&base(), "fVfgQ", 2).unwrap().vfg_quality, apply_index(&base(), "fVfgQ", 3)), (3, 2, None));
        assert_eq!((apply_num(&base(), "fVsrStrength", 140.0).unwrap().vsr_strength, apply_num(&base(), "fNisSharp", -3.0).unwrap().nis_sharpness), (100, 0));
        let moved = apply_num(&base(), "fOffset", -40.2).unwrap();
        assert_eq!((moved.audio_sync, moved.audio_offset_ms), (1, -40));
    }
}
