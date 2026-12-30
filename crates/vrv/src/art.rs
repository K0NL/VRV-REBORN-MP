//! Images for the UI: posters, AniList covers/banners, episode thumbnails and
//! Fix-match search covers. Decoded off the UI thread and shrunk to the size
//! they are shown at (a full-size cover would hold ~5 MB of pixels each).
use std::collections::HashMap;
use std::io::Read;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// 2:3 posters / covers (grid ~200 px wide, show page 180 px).
    Cover,
    /// 16:9 cards and the show page banner.
    Banner,
    /// Episode thumbnails (112 x 63).
    Thumb,
    /// Fix match results (46 x 66).
    Small,
}

impl Kind {
    /// Longest edge kept, in pixels (about 2x the shown size for sharpness).
    fn max_edge(self) -> u32 {
        match self {
            Kind::Cover => 480,
            Kind::Banner => 1600,
            Kind::Thumb => 256,
            Kind::Small => 132,
        }
    }
}

enum Slot {
    Pending,
    Ready(Image),
    Failed,
}

struct Job {
    key: String,
    source: Source,
    kind: Kind,
}

enum Source {
    File(String),
    Url(String),
}

pub struct ArtCache {
    slots: HashMap<String, Slot>,
    local: Sender<Job>,
    remote: Sender<Job>,
}

type Done = (String, Option<SharedPixelBuffer<Rgba8Pixel>>);

fn spawn_worker(name: &str) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).user_agent("VRV-REBORN-MP (personal media player)").build();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for job in rx {
                let bytes = match &job.source {
                    Source::File(p) => std::fs::read(p).ok(),
                    Source::Url(u) => agent.get(u).call().ok().and_then(|r| {
                        let mut b = Vec::new();
                        r.into_reader().take(8 * 1024 * 1024).read_to_end(&mut b).ok().map(|_| b)
                    }),
                };
                let buf = bytes.and_then(|b| decode(&b, job.kind.max_edge()));
                let done: Done = (job.key, buf);
                let _ = slint::invoke_from_event_loop(move || crate::on_art_ready(done.0, done.1));
            }
        })
        .expect("art worker");
    tx
}

fn decode(bytes: &[u8], max_edge: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > max_edge {
        img.resize(max_edge, max_edge, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

impl ArtCache {
    pub fn new() -> Self {
        Self { slots: HashMap::new(), local: spawn_worker("vrv-art"), remote: spawn_worker("vrv-art-net") }
    }

    fn get(&mut self, source: Source, kind: Kind) -> Option<Image> {
        let id = match &source {
            Source::File(p) | Source::Url(p) => p.clone(),
        };
        let key = format!("{kind:?}|{id}");
        match self.slots.get(&key) {
            Some(Slot::Ready(img)) => return Some(img.clone()),
            Some(Slot::Pending | Slot::Failed) => return None,
            None => {}
        }
        self.slots.insert(key.clone(), Slot::Pending);
        let tx = if matches!(source, Source::Url(_)) { &self.remote } else { &self.local };
        let _ = tx.send(Job { key, source, kind });
        None
    }

    /// An image file on disk; None until decoded (the UI shows generated art).
    pub fn file(&mut self, path: &str, kind: Kind) -> Option<Image> {
        if path.is_empty() {
            return None;
        }
        self.get(Source::File(path.to_string()), kind)
    }

    /// An https image (Fix match search covers).
    pub fn url(&mut self, url: &str, kind: Kind) -> Option<Image> {
        if !url.starts_with("https://") {
            return None;
        }
        self.get(Source::Url(url.to_string()), kind)
    }

    /// A decode finished. Returns true when something new can be shown.
    pub fn finish(&mut self, key: String, buf: Option<SharedPixelBuffer<Rgba8Pixel>>) -> bool {
        match buf {
            Some(b) => {
                self.slots.insert(key, Slot::Ready(Image::from_rgba8(b)));
                true
            }
            None => {
                self.slots.insert(key, Slot::Failed);
                false
            }
        }
    }

    /// Files that weren't there may be now: they're looked for again.
    pub fn retry(&mut self) {
        self.slots.retain(|_, s| !matches!(s, Slot::Failed));
    }

    /// Forget images of a show whose metadata was replaced (new cover files
    /// can have the same name).
    pub fn forget_prefix(&mut self, path_prefix: &str) {
        self.slots.retain(|k, _| !k.split_once('|').is_some_and(|(_, p)| p.starts_with(path_prefix)));
    }
}

/// The web UI's hue(): a stable hue per title.
pub fn hue(s: &str) -> u32 {
    let mut h: u32 = 0;
    for c in s.chars() {
        let mut buf = [0u16; 2];
        let unit = c.encode_utf16(&mut buf)[0];
        h = h.wrapping_mul(31).wrapping_add(unit as u32);
    }
    h % 360
}

fn hsl(h: f32, s: f32, l: f32, a: f32) -> slint::Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h % 360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    slint::Color::from_argb_u8((a * 255.0).round() as u8, to(r), to(g), to(b))
}

/// Colours of the generated art for a title: (glow, base).
pub fn colors(title: &str) -> (slint::Color, slint::Color) {
    let h = hue(if title.is_empty() { "?" } else { title }) as f32;
    (hsl(h, 0.45, 0.34, 0.95), hsl((h + 200.0) % 360.0, 0.40, 0.22, 1.0))
}

/// "Frieren: Beyond Journey's End" -> "FB".
pub fn initials(title: &str) -> String {
    let cleaned: String = title.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { ' ' }).collect();
    let s: String = cleaned.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if s.is_empty() { "?".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_and_hue() {
        assert_eq!(initials("Frieren: Beyond Journey's End"), "FB");
        assert_eq!(initials("!!"), "?");
        assert_eq!(initials("dandadan"), "D");
        // Same as the web UI: "a" = 97
        assert_eq!(hue("a"), 97);
        assert_eq!(hue("ab"), (97 * 31 + 98) % 360);
    }
}
