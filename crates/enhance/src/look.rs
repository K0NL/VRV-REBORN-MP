//! What's done to the picture, in words: `size=1440,sharpen=clean,tier=4,...`.
//!
//! Every word is one control of VRV's enhancement drawer (crates/vrv/src/
//! presets.rs has the same codes, and says what goes with what). What isn't
//! named stays off, or as the engine has it.

use veyra_sys as sys;

/// How a picture is made larger, or sharper.
const SHARPEN: [(&str, [u32; 4]); 7] = [
    ("standard", [1, 2, 3, 4]),
    ("clean", [16, 17, 18, 19]),
    ("streaming", [21, 21, 23, 23]),
    ("dlss", [0, 0, 0, 0]),
    ("nis", [24, 24, 24, 24]),
    ("fsr", [5, 5, 5, 5]),
    // At its own size: without `size`.
    ("deblur", [12, 13, 14, 15]),
];
const METHODS: [(&str, u32, u32); 3] = [("vfg", sys::VEYRA_FG_VFG, 8), ("dlss", sys::VEYRA_FG_DLSS, 6), ("fsr", sys::VEYRA_FG_FSR, 2)];

pub const WORDS: &str = "\
  size=1440|2160          make the picture this many lines high
  sharpen=standard|clean|streaming|dlss|nis|fsr|deblur
  tier=1..4               how hard it tries (standard, clean, streaming, deblur)
  strength=0..100         of RTX Video SR; nis=0..100 for NIS
  denoise=<0..100>:<0..100>  noise in brightness and in colour
  dlssnr                  DLSS noise reduction
  deband=1..3
  aa=fxaa|smaa|mlaa|dlaa  aatier=0..3
  times=2..8              this many pictures for each one of the file
  every=2..4              but only every second (third, fourth) of them comes
                          out: 24 a second with times=5,every=2 become an even 60
  by=vfg|dlss|fsr
  model=0..5              VFG: 0 low, 1 medium, 2 high, 3 high+medium, 4 high+low, 5 medium+low
  motion=540|720|864|1080 VFG medium: the size motion is looked for at
  fine=540|480|448        the same for VFG high
  flow=0..2               DLSS: how carefully motion is measured
  edges  steady  subs     generated pictures: repair the edges, calm flicker, keep burned-in subtitles
  hdr                     RTX Video HDR";

fn default() -> sys::veyra_settings {
    let mut s = sys::veyra_settings::default();
    // SAFETY: a valid place to write to.
    unsafe { sys::veyra_settings_default(&mut s) };
    s.sr = 0;
    s.multiplier = 1;
    s.fg_backend = sys::VEYRA_FG_VFG;
    s.vfg_quality = 1;
    s.flow_quality = 2;
    s
}

/// What the engine does to a picture, and how many of them come out.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub settings: sys::veyra_settings,
    pub every: u32,
}

pub fn read(words: &str) -> Result<Look, String> {
    let mut s = default();
    let (mut size, mut sharpen, mut tier, mut every) = (0, None, 4usize, 1);
    for w in words.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let (name, value) = w.split_once('=').unwrap_or((w, ""));
        let bad = || format!("\"{w}\" isn't something it can do");
        let number = |from: u32, to: u32| value.parse::<u32>().ok().filter(|n| (from..=to).contains(n)).ok_or_else(bad);
        let one_of = |all: &[u32]| value.parse::<u32>().ok().filter(|n| all.contains(n)).ok_or_else(bad);
        match name {
            "size" => size = one_of(&[1440, 2160])?,
            "sharpen" => sharpen = Some(SHARPEN.iter().find(|x| x.0 == value).ok_or_else(bad)?),
            "tier" => tier = number(1, 4)? as usize,
            "strength" => s.vsr_strength = number(0, 100)?,
            "nis" => s.nis_sharpness = number(0, 100)?,
            "denoise" => {
                let (a, b) = value.split_once(':').ok_or_else(bad)?;
                let share = |x: &str| x.parse::<u32>().ok().filter(|n| *n <= 100).map(|n| n as f32 / 100.0).ok_or_else(bad);
                (s.video_denoise, s.denoise_luma, s.denoise_chroma) = (1, share(a)?, share(b)?);
            }
            "dlssnr" => s.nr = 1,
            "deband" => s.deband = number(1, 3)?,
            "aa" => {
                s.aa_method = ["fxaa", "smaa", "mlaa", "dlaa"].iter().position(|m| *m == value).ok_or_else(bad)? as u32;
                s.aa = 1;
                s.aa_quality = [2, 2, 0, 0][s.aa_method as usize];
            }
            "aatier" => s.aa_quality = number(0, 3)?.min([2, 3, 0, 0][s.aa_method.min(3) as usize]),
            "times" => s.multiplier = number(1, 8)?,
            "every" => every = number(1, 4)?,
            "by" => s.fg_backend = METHODS.iter().find(|m| m.0 == value).ok_or_else(bad)?.1,
            "model" => s.vfg_quality = number(0, 5)?,
            "motion" => s.vfg_flow_resolution = one_of(&[540, 720, 864, 1080])?,
            "fine" => s.vfg_high_flow_resolution = one_of(&[540, 480, 448])?,
            "flow" => s.flow_quality = number(0, 2)?,
            "edges" => s.fg_border_guard = 1,
            "steady" => s.fg_anti_flicker = 1,
            "subs" => s.subtitle_hold = 1,
            "hdr" => s.video_hdr = 1,
            _ => return Err(bad()),
        }
    }
    if let Some((name, tiers)) = sharpen {
        s.video_sr_quality = tiers[tier - 1];
        if (*name == "deblur") == (size > 0) {
            return Err(if size > 0 { "sharpen=deblur works at the video's own size".into() } else { format!("sharpen={name} needs a size") });
        }
        s.sr = 1;
    } else if size > 0 {
        (s.sr, s.video_sr_quality) = (1, SHARPEN[1].1[tier - 1]);
    }
    s.sr_target = if size == 1440 { sys::VEYRA_SR_QHD } else { sys::VEYRA_SR_4K };
    let most = METHODS.iter().find(|m| m.1 == s.fg_backend).map_or(1, |m| m.2);
    if s.multiplier > most {
        return Err(format!("times={}: at most {most} with this method", s.multiplier));
    }
    if every > s.multiplier {
        return Err(format!("every={every}: fewer pictures than the file has"));
    }
    Ok(Look { settings: s, every })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_settings() {
        let read = |w| super::read(w).map(|l| l.settings);
        let s = read("size=1440, sharpen=clean,tier=3,strength=80,times=5,model=1,motion=720,denoise=15:50,deband=2,aa=smaa,edges").unwrap();
        assert_eq!((s.sr, s.sr_target, s.video_sr_quality, s.vsr_strength), (1, sys::VEYRA_SR_QHD, 18, 80));
        assert_eq!((s.multiplier, s.fg_backend, s.vfg_quality, s.vfg_flow_resolution, s.fg_border_guard), (5, sys::VEYRA_FG_VFG, 1, 720, 1));
        assert_eq!((s.video_denoise, s.denoise_luma, s.denoise_chroma, s.deband, s.aa, s.aa_method, s.aa_quality), (1, 0.15, 0.5, 2, 1, 1, 2));
        // Nothing asked for: nothing done.
        let s = read("").unwrap();
        assert_eq!((s.sr, s.multiplier, s.video_denoise, s.nr, s.deband, s.aa, s.video_hdr), (0, 1, 0, 0, 0, 0, 0));
        // A size alone is made the clean way.
        assert_eq!(read("size=2160").unwrap().video_sr_quality, 19);
        assert_eq!((read("sharpen=deblur,tier=2").unwrap().video_sr_quality, read("sharpen=deblur,tier=2").unwrap().sr), (13, 1));
        assert_eq!((super::read("times=5,every=2").unwrap().every, super::read("times=5").unwrap().every), (2, 1));
        for bad in ["times=2,every=3", "size=1080", "sharpen=deblur,size=1440", "sharpen=clean", "times=9", "times=7,by=dlss", "denoise=20", "strength=101", "nonsense", "motion=600", "size"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    /// Everything that can be said is something the engine takes.
    #[test]
    fn the_engine_takes_them() {
        for words in ["size=2160,sharpen=streaming,times=8", "sharpen=deblur,times=2,by=dlss", "size=1440,sharpen=nis,nis=40", "size=1440,sharpen=dlss", "times=4,model=2,fine=448", "times=5,model=5,motion=1080", "aa=dlaa,hdr,dlssnr", "aa=fxaa,aatier=3"] {
            let s = read(words).unwrap().settings;
            let mut why = [0; 256];
            // SAFETY: valid pointers and the buffer's length.
            let r = unsafe { sys::veyra_settings_validate(&s, why.as_mut_ptr(), why.len() as u32) };
            assert_eq!(r, sys::VEYRA_OK, "{words}");
        }
    }
}
