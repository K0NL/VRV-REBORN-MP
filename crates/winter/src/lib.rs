//! VRV's winter looks (Settings): "Snowed in", with snow that falls and lies
//! on the covers, and "Northern lights". Only what is drawn is made here, as
//! plain numbers and pixels: the app and the server's pages put it on the
//! screen, and look the same because of it.
//!
//! Everything that moves goes by the time alone and keeps no state, so it
//! carries on where it was from one page to the next, and after a pause.

use std::f64::consts::TAU;

/// Which look is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Off,
    Snow,
    Lights,
}

impl Look {
    /// As the settings keep it: "", "snow" or "lights".
    pub fn word(self) -> &'static str {
        match self {
            Look::Off => "",
            Look::Snow => "snow",
            Look::Lights => "lights",
        }
    }

    /// Anything unknown is off.
    pub fn of(word: &str) -> Look {
        match word {
            "snow" => Look::Snow,
            "lights" => Look::Lights,
            _ => Look::Off,
        }
    }
}

/// A picture: rows of red, green, blue and alpha (not multiplied in).
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    fn draw(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 4]) -> Pixels {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend(f(x, y).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            }
        }
        Pixels { w, h, rgba }
    }
}

/// The same number from 0 to 1 for the same two, with no pattern to see.
fn chance(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77).rotate_left(13);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    ((h ^ (h >> 15)) >> 8) as f32 / (1u32 << 24) as f32
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn sin(v: f64) -> f32 {
    (v % TAU).sin() as f32
}

// ------------------------------------------------------------- what falls

/// What a flake is drawn with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Dot,
    /// One of the CRYSTALS.
    Crystal(u8),
}

/// One flake (or star): its middle, half its size, how clear it is, and how
/// far it's turned (radians).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flake {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub a: f32,
    pub turn: f32,
    pub kind: Kind,
}

/// The snow is a pattern this large, repeated over larger windows. Its size
/// never changes: a window that does shows more or less of the same snow.
const TILE: (f32, f32) = (2600.0, 1500.0);
/// A flake is outside the pattern for this long, so none pops up.
const EDGE: f32 = 40.0;

/// In front of the pages, or behind them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Behind,
    Front,
}

/// How many flakes and stars the pattern has.
fn amount(look: Look, layer: Layer) -> (u32, u32) {
    match (look, layer) {
        (Look::Snow, Layer::Behind) => (440, 0),
        (Look::Snow, Layer::Front) => (250, 0),
        (Look::Lights, Layer::Behind) => (200, 330),
        _ => (0, 0),
    }
}

/// How far the wind has carried everything by now: it turns, slowly.
fn carried(t: f64) -> f32 {
    -66.0 * sin(t * 0.21 + TAU / 4.0) - 180.0 * sin(t * 0.067 + 3.57)
}

fn flake(seed: u32, i: u32, t: f64) -> Flake {
    let one = |n: u32| chance(seed.wrapping_add(n * 7919), i);
    // Most are far away: small, slow and faint.
    let z = one(1).powf(1.7);
    let speed = 16.0 + z * 40.0;
    let round = TILE.1 + 2.0 * EDGE;
    let fallen = f64::from(one(2) * round) + t * f64::from(speed);
    let turns = (fallen / f64::from(round)).floor();
    let y = (fallen - turns * f64::from(round)) as f32 - EDGE;
    let (sway, phase) = (mix(0.5, 1.3, one(3)), f64::from(one(4)) * TAU);
    // Somewhere else each time it comes down again.
    let from = chance(seed ^ (turns as i64 as u32), i) * TILE.0;
    let x = (from + (0.35 + z) * carried(t) + 11.0 / sway * sin(phase + t * f64::from(sway))).rem_euclid(TILE.0);
    if one(5) < 0.07 {
        let spin = f64::from(mix(-0.6, 0.6, one(6)) * sway);
        return Flake { x, y, r: 7.0 + z * 4.0, a: 0.35 + z * 0.4, turn: ((phase + t * spin) % TAU) as f32, kind: Kind::Crystal((one(7) * CRYSTALS as f32) as u8) };
    }
    Flake { x, y, r: (1.3 + z * 3.4) * 1.35, a: 0.28 + z * 0.58, turn: 0.0, kind: Kind::Dot }
}

/// The flakes and stars in a window `w` by `h`, at `t` seconds. `out` is
/// emptied first.
pub fn falling(look: Look, layer: Layer, t: f64, w: f32, h: f32, out: &mut Vec<Flake>) {
    out.clear();
    let (flakes, stars) = amount(look, layer);
    let seed = if layer == Layer::Front { 0x5107 } else { 0x1CE };
    let mut put = |f: Flake| {
        let mut top = 0.0;
        while top < h + EDGE {
            let mut left = 0.0;
            while left < w + EDGE {
                let (x, y) = (f.x + left, f.y + top);
                if x > -f.r && x < w + f.r && y > -f.r && y < h + f.r {
                    out.push(Flake { x, y, ..f });
                }
                left += TILE.0;
            }
            top += TILE.1;
        }
    };
    for i in 0..stars {
        let one = |n: u32| chance(0x57A2 + n, i);
        let blink = sin(f64::from(one(4)) * TAU + t * f64::from(mix(0.3, 1.2, one(5)))).abs();
        put(Flake { x: one(1) * TILE.0, y: one(2) * TILE.1, r: mix(0.7, 1.9, one(3)) * 1.6, a: 0.25 + 0.5 * blink, ..Flake::default() });
    }
    (0..flakes).for_each(|i| put(flake(seed, i, t)));
}

/// Snow knocked off a cover: it flies up a little, and falls.
#[derive(Default)]
pub struct Bits {
    all: Vec<Bit>,
    made: u32,
}

struct Bit {
    at: Flake,
    vx: f32,
    vy: f32,
}

impl Bits {
    /// The most there are at once.
    pub const MOST: usize = 160;

    /// Off an edge from `x` on, `w` wide, at `y`.
    pub fn knock(&mut self, x: f32, y: f32, w: f32) {
        let n = ((w / 3.4) as usize).clamp(8, 110).min(Self::MOST - self.all.len());
        for _ in 0..n {
            self.made = self.made.wrapping_add(1);
            let one = |n: u32| chance(0xB175 + n, self.made);
            let at = Flake { x: x + one(1) * w, y: y - one(2) * 13.0, r: mix(1.6, 4.4, one(3)) * 1.4, a: 1.0, ..Flake::default() };
            self.all.push(Bit { at, vx: mix(-34.0, 34.0, one(4)), vy: mix(-60.0, 10.0, one(5)) });
        }
    }

    /// `dt` seconds on.
    pub fn step(&mut self, dt: f32) {
        for b in &mut self.all {
            b.vy += 420.0 * dt;
            b.at.x += b.vx * dt;
            b.at.y += b.vy * dt;
            b.at.a -= 0.85 * dt;
        }
        self.all.retain(|b| b.at.a > 0.0);
    }

    pub fn flakes(&self) -> impl Iterator<Item = Flake> + '_ {
        self.all.iter().map(|b| b.at)
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

// ------------------------------------------------------------- its pictures

/// A flake: bright in the middle, soft at its edge. `size` pixels wide.
pub fn dot(size: u32) -> Pixels {
    let half = size as f32 / 2.0;
    Pixels::draw(size, size, |x, y| {
        let d = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half) / half;
        let a = if d < 0.38 { mix(1.0, 0.55, d / 0.38) } else { mix(0.55, 0.0, (d - 0.38) / 0.62) };
        [0.92, 0.957, 1.0, a]
    })
}

pub const CRYSTALS: u8 = 3;

/// A flake close enough to see its arms.
pub fn crystal(kind: u8, size: u32) -> Pixels {
    // Along an arm: where its side arms start, and how long they are.
    let sides: &[(f32, f32)] = match kind {
        0 => &[(0.4, 0.26), (0.64, 0.18)],
        1 => &[(0.55, 0.3)],
        _ => &[(0.3, 0.16), (0.5, 0.24), (0.7, 0.14)],
    };
    let half = size as f32 / 2.0;
    let to_line = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let k = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (p.0 - a.0 - k * dx).hypot(p.1 - a.1 - k * dy)
    };
    Pixels::draw(size, size, |x, y| {
        let (px, py) = ((x as f32 + 0.5 - half) / half, (y as f32 + 0.5 - half) / half);
        // Six arms, each its own mirror image: one half of one is enough.
        let sixth = std::f32::consts::TAU / 6.0;
        let turn = (py.atan2(px) + sixth / 2.0).rem_euclid(sixth) - sixth / 2.0;
        let r = px.hypot(py);
        let p = (r * turn.cos(), (r * turn.sin()).abs());
        let near = sides.iter().map(|&(at, long)| to_line(p, (at, 0.0), (at + long * 0.6, long * 0.86))).fold(to_line(p, (0.0, 0.0), (0.86, 0.0)), f32::min);
        [0.95, 0.973, 1.0, (0.052 - near) * half * 0.8 + 0.5]
    })
}

/// The snow on an edge goes this far above it...
pub const CAP_UP: f32 = 22.0;
/// ...and this far below, where it hangs over it and around the corners.
pub const CAP_DOWN: f32 = 16.0;

/// The snow that lies on the top edge of something `w` wide with round
/// corners, CAP_UP + CAP_DOWN high. `deep`: 1 on something large, less on a
/// button. Each `seed` lies differently. `scale`: pixels for each one of `w`.
pub fn cap(w: f32, radius: f32, deep: f32, scale: f32, seed: u32) -> Pixels {
    /// Each pixel is looked at in this many places from left to right.
    const FINE: u32 = 3;
    let q = chance(0xCA9, seed) * 9.0;
    // Where it begins and ends at `x`, from the edge down.
    let at = |x: f32| {
        let side = x.min(w - x).max(0.0);
        let corner = if side < radius { (radius - (radius * radius - (radius - side).powi(2)).sqrt()) * 0.85 } else { 0.0 };
        let ends = (side / 36.0).min(1.0);
        let ends = (ends * (2.0 - ends)).sqrt();
        let high = (14.0 + 3.7 * (x * 0.032 + q).sin() + 2.7 * (x * 0.078 + q * 2.0).sin()) * deep * ends;
        let over = (high * 0.34).min(5.0) * (0.72 + 0.28 * (x * 0.092 + q).sin());
        (corner - high, corner + 0.6 * ends + over)
    };
    let (pw, ph) = ((w * scale).round().max(1.0) as u32, ((CAP_UP + CAP_DOWN) * scale).round().max(1.0) as u32);
    let columns: Vec<(f32, f32)> = (0..pw * FINE).map(|i| at((i as f32 + 0.5) / (pw * FINE) as f32 * w)).collect();
    Pixels::draw(pw, ph, |x, y| {
        let y = (y as f32 + 0.5) / scale - CAP_UP;
        let (mut lies, mut shade, mut dark) = (0.0, 0.0, 0.0);
        for &(top, low) in &columns[(x * FINE) as usize..((x + 1) * FINE) as usize] {
            let inside = (((y - top) * scale + 0.5).clamp(0.0, 1.0)) * (((low - y) * scale + 0.5).clamp(0.0, 1.0));
            // Nothing lies here: no line where nothing is.
            let inside = inside * ((low - top) / 1.5).clamp(0.0, 1.0);
            lies += inside;
            shade += inside * ((y - top) / (low - top).max(1.0)).clamp(0.0, 1.0);
            // Its shadow on what it hangs over.
            dark += (1.0 - (y - low).max(0.0) / 6.0).max(0.0).powi(2) * ((low - top) / 8.0).clamp(0.0, 1.0) * f32::from(y > 0.0);
        }
        let n = FINE as f32;
        let (lies, shade, dark) = (lies / n, if lies > 0.0 { shade / lies } else { 0.0 }, dark / n * 0.42);
        // White on top, blue in its own shadow.
        let k = shade.powf(1.5);
        let snow = [mix(1.0, 0.62, k), mix(1.0, 0.77, k), mix(1.0, 0.94, k)];
        let a = lies + dark * (1.0 - lies);
        let of = |c: f32, d: f32| if a > 0.0 { (c * lies + d * dark * (1.0 - lies)) / a } else { c };
        [of(snow[0], 0.016), of(snow[1], 0.05), of(snow[2], 0.11), a]
    })
}

/// How far icicles hang down at most.
pub const ICE: f32 = 24.0;

/// Icicles under an edge `w` wide, ICE high.
pub fn icicles(w: f32, scale: f32, seed: u32) -> Pixels {
    let one = |i: u32, n: u32| chance(0x1C1C + seed * 31 + n, i);
    let all: Vec<(f32, f32, f32)> = (0..)
        .map(|i| (26.0 + i as f32 * 34.0 + mix(-11.0, 11.0, one(i, 1)), mix(5.0, 21.0, one(i, 2).powf(1.3)), mix(2.0, 3.8, one(i, 3))))
        .take_while(|c| c.0 < w - 20.0)
        .collect();
    Pixels::draw((w * scale).round().max(1.0) as u32, (ICE * scale).round() as u32, |x, y| {
        let (x, y) = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
        let i = all.partition_point(|c| c.0 < x);
        let near = |c: &(f32, f32, f32)| {
            let down = y / c.1;
            let half = if down < 1.0 { c.2 * (1.0 - down).powf(1.35) } else { return 0.0 };
            ((half - (x - c.0).abs()) * scale + 0.5).clamp(0.0, 1.0) * mix(0.86, 0.42, down)
        };
        let a = all[i.saturating_sub(1)..all.len().min(i + 1)].iter().map(near).fold(0.0, f32::max);
        let k = y / ICE;
        [mix(0.93, 0.6, k), mix(0.965, 0.82, k), 1.0, a]
    })
}

// ------------------------------------------------------------- the lights

struct Band {
    colour: [f32; 3],
    /// Where its lower edge is, and how far up it goes (of the window).
    low: f32,
    high: f32,
    speed: f64,
    strength: f32,
}

const BANDS: [Band; 3] = [
    Band { colour: [0.235, 0.94, 0.745], low: 0.52, high: 0.5, speed: 1.0, strength: 0.6 },
    Band { colour: [0.275, 0.686, 1.0], low: 0.8, high: 0.55, speed: 1.35, strength: 0.6 },
    Band { colour: [0.588, 0.431, 1.0], low: 0.33, high: 0.36, speed: 0.8, strength: 0.52 },
];

/// The northern lights at `t` seconds, over a window that is `wide` across.
/// Made small (`w` by `h`) and shown over all of the window: that's what makes
/// them soft. `strength`: 1 as they are.
pub fn lights(t: f64, wide: f32, w: u32, h: u32, strength: f32) -> Pixels {
    let mut sum = vec![[0f32; 4]; (w * h) as usize];
    for (k, b) in BANDS.iter().enumerate() {
        let time = t * 0.16 * b.speed + k as f64 * 9.0;
        for x in 0..w {
            let u = f64::from(x as f32 / w as f32 * wide / 1280.0);
            let low = b.low + 0.09 * sin(u * 5.0 + time) + 0.05 * sin(u * 11.0 - time * 1.4) + 0.02 * sin(u * 27.0 + time * 2.1);
            let rays = 0.72 + 0.28 * sin(u * 64.0 + time * 3.2) * sin(u * 23.0 - time * 1.7);
            let bright = (0.55 + 0.45 * sin(u * 7.0 - time * 0.9 + k as f64)) * rays * b.strength * strength;
            let high = b.high * (0.72 + 0.28 * sin(u * 9.0 + time * 1.2));
            let from = (((low - high) * h as f32).floor().max(0.0)) as u32;
            let to = ((low * h as f32).ceil().clamp(0.0, h as f32)) as u32;
            for y in from..to {
                // From its top down: a long faint veil, a bright edge, and dark.
                let v = ((y as f32 + 0.5) / h as f32 - (low - high)) / high;
                let v = if !(0.0..1.0).contains(&v) { 0.0 } else if v < 0.55 { 0.35 * (v / 0.55).powf(1.4) } else if v < 0.86 { mix(0.35, 1.0, smooth((v - 0.55) / 0.31)) } else { 1.0 - smooth((v - 0.86) / 0.14) };
                let s = &mut sum[(y * w + x) as usize];
                for (to, c) in s.iter_mut().zip(b.colour) {
                    *to += c * v * bright;
                }
                s[3] += v * bright;
            }
        }
    }
    Pixels::draw(w, h, |x, y| {
        let [r, g, b, a] = sum[(y * w + x) as usize];
        if a <= 0.0 {
            return [0.0; 4];
        }
        // A little noise: without it, the soft edges show steps.
        [r / a, g / a, b / a, a.min(0.92) + (chance(x + 1, y + 1) - 0.5) / 255.0]
    })
}

/// The lights on a page in a browser: how wide its window counts as, and the
/// size they're made in. The same for all windows that lie, and for all that
/// stand: the server draws the first picture without knowing which it is.
pub fn sky(lying: bool) -> (f32, u32, u32) {
    if lying { (1440.0, 240, 150) } else { (560.0, 110, 200) }
}

fn smooth(k: f32) -> f32 {
    k * k * (3.0 - 2.0 * k)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_798_600_000.0;

    fn at(look: Look, layer: Layer, t: f64, w: f32, h: f32) -> Vec<Flake> {
        let mut v = Vec::new();
        falling(look, layer, t, w, h, &mut v);
        v
    }

    #[test]
    fn words_there_and_back() {
        for l in [Look::Off, Look::Snow, Look::Lights] {
            assert_eq!(Look::of(l.word()), l);
        }
        assert_eq!((Look::of("lots"), Look::default()), (Look::Off, Look::Off));
    }

    #[test]
    fn flakes_move_on_smoothly() {
        // A sixtieth of a second later each is a little further, never
        // somewhere else (but the few that start again, outside the pattern).
        let mut jumps = 0;
        for i in 0..440 {
            for step in 0..240 {
                let t = NOW + f64::from(step) / 60.0;
                let (a, b) = (flake(0x1CE, i, t), flake(0x1CE, i, t + 1.0 / 60.0));
                let (dx, dy) = (((b.x - a.x + TILE.0 / 2.0).rem_euclid(TILE.0) - TILE.0 / 2.0).abs(), b.y - a.y);
                if dy < 0.0 {
                    assert!(a.y > TILE.1 && b.y < 0.0, "started again in sight: {a:?} {b:?}");
                    jumps += 1;
                } else {
                    assert!(dx < 1.8 && dy > 0.2 && dy < 1.0, "{dx} {dy}");
                }
            }
        }
        assert!(jumps < 80, "{jumps}");
    }

    #[test]
    fn a_window_that_changes_shows_the_same_snow() {
        let (small, large) = (at(Look::Snow, Layer::Behind, NOW, 900.0, 600.0), at(Look::Snow, Layer::Behind, NOW, 900.0, 700.0));
        assert!(small.iter().all(|f| large.contains(f)) && large.len() > small.len());
        // About as many for its size, also when it's larger than the pattern.
        for (w, h) in [(1440.0, 900.0), (3840.0, 2160.0)] {
            let n = at(Look::Snow, Layer::Behind, NOW, w, h).len() as f32;
            let want = 440.0 * w * h / (TILE.0 * TILE.1);
            assert!((n / want - 1.0).abs() < 0.25, "{n} of {want}");
        }
        assert!(at(Look::Off, Layer::Behind, NOW, 900.0, 600.0).is_empty() && at(Look::Lights, Layer::Front, NOW, 900.0, 600.0).is_empty());
        assert!(!at(Look::Lights, Layer::Behind, NOW, 900.0, 600.0).is_empty());
    }

    #[test]
    fn what_is_knocked_off_falls_and_goes() {
        let mut b = Bits::default();
        b.knock(100.0, 50.0, 300.0);
        let n = b.flakes().count();
        assert!(n > 60 && b.flakes().all(|f| (100.0..=400.0).contains(&f.x) && f.y <= 50.0));
        (0..20).for_each(|_| b.knock(0.0, 0.0, 900.0));
        assert_eq!(b.flakes().count(), Bits::MOST);
        (0..40).for_each(|_| b.step(1.0 / 60.0));
        assert!(b.flakes().all(|f| f.a < 0.5) && b.flakes().map(|f| f.y).sum::<f32>() / 160.0 > 40.0);
        (0..60).for_each(|_| b.step(1.0 / 60.0));
        assert!(b.is_empty());
    }

    #[test]
    fn snow_lies_on_the_edge_and_nowhere_else() {
        let (w, scale) = (168.0, 1.5);
        let p = cap(w, 12.0, 0.8, scale, 3);
        assert_eq!((p.w, p.h, p.rgba.len()), (252, 57, 252 * 57 * 4));
        let alpha = |x: f32, y: f32| p.rgba[(((y + CAP_UP) * scale) as usize * p.w as usize + (x * scale) as usize) * 4 + 3];
        // All along the edge, but not above it at the top of the picture, nor
        // at its bottom.
        assert!((20..148).all(|x| alpha(x as f32, -1.0) == 255), "a gap");
        assert!((0..168).all(|x| alpha(x as f32, -CAP_UP) == 0 && alpha(x as f32, 15.0) < 40));
        // Round a round corner.
        assert_eq!(alpha(0.4, -4.0), 0);
        assert!(cap(w, 12.0, 0.8, scale, 4) != p && cap(w, 12.0, 0.8, scale, 3) == p);
        // The deepest still fits.
        for seed in 0..12 {
            let p = cap(1200.0, 20.0, 1.0, 1.0, seed);
            assert!(p.rgba[..1200 * 4].chunks(4).all(|c| c[3] < 90), "cut off at the top");
        }
    }

    #[test]
    fn icicles_hang_from_the_edge() {
        let p = icicles(600.0, 1.0, 1);
        let row = |y: usize| p.rgba[y * 600 * 4..(y + 1) * 600 * 4].chunks(4).filter(|c| c[3] > 100).count();
        assert!(row(0) > row(6) && row(6) > row(14) && row(23) == 0);
        // None: too narrow for one.
        assert!(icicles(30.0, 1.0, 1).rgba.chunks(4).all(|c| c[3] == 0));
    }

    #[test]
    fn lights_move_slowly_and_leave_room_to_read() {
        let (a, b, c) = (lights(NOW, 1440.0, 160, 100, 1.0), lights(NOW + 1.0 / 30.0, 1440.0, 160, 100, 1.0), lights(NOW + 20.0, 1440.0, 160, 100, 1.0));
        let apart = |a: &Pixels, b: &Pixels| a.rgba.chunks(4).zip(b.rgba.chunks(4)).map(|(x, y)| u32::from(x[3].abs_diff(y[3]))).max().unwrap();
        assert!(apart(&a, &b) < 14, "{}", apart(&a, &b));
        assert!(apart(&a, &c) > 40);
        let mean = |p: &Pixels| p.rgba.chunks(4).map(|c| f32::from(c[3])).sum::<f32>() / 16000.0 / 255.0;
        for t in 0..60 {
            let m = mean(&lights(NOW + f64::from(t) * 37.0, 1440.0, 160, 100, 1.0));
            assert!((0.04..0.32).contains(&m), "{m}");
        }
    }

    #[test]
    fn small_pictures() {
        let d = dot(32);
        assert!(d.rgba[(16 * 32 + 16) * 4 + 3] > 240 && d.rgba[3] == 0);
        for k in 0..CRYSTALS {
            let c = crystal(k, 48);
            let on = c.rgba.chunks(4).filter(|p| p[3] > 128).count();
            assert!((180..900).contains(&on) && c.rgba[3] == 0, "{on}");
        }
    }
}
