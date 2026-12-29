//! The winter looks (Settings > Appearance) in VRV's window: "Snowed in" and
//! "Northern lights". crates/winter says where everything is and makes the
//! pictures; ui/winter.slint shows them.
//!
//! They move only while they're seen and nothing better needs the PC: not
//! while a video is open, while another program is in front, or when Windows
//! is set to show no animations. Then they stay as they are.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, VecModel};
use winter::{Bits, Flake, Kind, Layer, Look, Pixels};

use crate::{FlakeView, MainWindow, Winter as Shown};

/// How often it moves on: 60 FPS, also on a faster screen.
pub const STEP: Duration = Duration::from_millis(16);
/// A flake's picture, from faint (0) to clear.
const LEVELS: usize = 12;
/// The lights' picture is this wide, and drawn anew every other step.
const LIGHTS: u32 = 240;
/// So long it takes until the most lies.
const FALLS: f32 = 90.0;

pub fn image(p: &Pixels) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&p.rgba, p.w, p.h))
}

/// Rows of one kind of flake. There are as many as were ever needed; those
/// not in use have no size.
#[derive(Default)]
struct Rows {
    all: Rc<VecModel<FlakeView>>,
    used: usize,
}

impl Rows {
    fn fill(&mut self, of: impl Iterator<Item = FlakeView>) {
        let mut n = 0;
        for f in of {
            if n < self.all.row_count() { self.all.set_row_data(n, f) } else { self.all.push(f) }
            n += 1;
        }
        (n..self.used).for_each(|i| self.all.set_row_data(i, FlakeView::default()));
        self.used = n;
    }

    fn model(&self) -> ModelRc<FlakeView> {
        self.all.clone().into()
    }
}

#[derive(Default)]
struct Sheet {
    dots: Rows,
    crystals: Rows,
}

impl Sheet {
    fn fill(&mut self, flakes: &[Flake]) {
        let level = |a: f32| (a * (LEVELS - 1) as f32).round().clamp(0.0, (LEVELS - 1) as f32) as i32;
        let view = |f: &Flake, kind: u8| FlakeView { x: f.x - f.r, y: f.y - f.r, size: f.r * 2.0, level: level(f.a), turn: f.turn.to_degrees(), kind: kind.into() };
        self.dots.fill(flakes.iter().filter(|f| f.kind == Kind::Dot).map(|f| view(f, 0)));
        self.crystals.fill(flakes.iter().filter_map(|f| if let Kind::Crystal(k) = f.kind { Some(view(f, k)) } else { None }));
    }
}

/// It, as the window shows it.
pub struct Winter {
    pub timer: Timer,
    look: Look,
    behind: Sheet,
    front: Sheet,
    bits: Bits,
    flakes: Vec<Flake>,
    /// Moved for this long since it was turned on, seconds; and when last.
    moved: f32,
    last: Option<Instant>,
    steps: u32,
    /// The window's size then.
    size: (f32, f32),
}

impl Winter {
    pub fn new() -> Self {
        Self { timer: Timer::default(), look: Look::Off, behind: Sheet::default(), front: Sheet::default(), bits: Bits::default(), flakes: Vec::new(), moved: 0.0, last: None, steps: 0, size: (0.0, 0.0) }
    }

    /// Hands the window what doesn't change, and what makes the snow on its
    /// covers.
    pub fn wire(&self, ui: &MainWindow) {
        let g = ui.global::<Shown>();
        g.set_dots(self.behind.dots.model());
        g.set_crystals(self.behind.crystals.model());
        g.set_front_dots(self.front.dots.model());
        g.set_front_crystals(self.front.crystals.model());
        let weak = ui.as_weak();
        let scale = move || weak.upgrade().map_or(1.0, |ui| ui.window().scale_factor());
        // Made when first asked for. The few widths and corners there are come
        // up again and again; a window that's being resized asks for more.
        let made: Rc<RefCell<HashMap<[u32; 5], Image>>> = Rc::default();
        let keep = move |key: [u32; 5], make: &dyn Fn() -> Pixels| -> Image {
            let mut made = made.borrow_mut();
            if made.len() > 80 && !made.contains_key(&key) {
                made.clear();
            }
            made.entry(key).or_insert_with(|| image(&make())).clone()
        };
        let (keep_ice, scale_ice) = (keep.clone(), scale.clone());
        g.on_cap(move |w, radius, deep, nth| {
            let (s, w) = (scale(), w.clamp(16.0, 4096.0));
            keep([w as u32, radius as u32, (deep * 100.0) as u32, nth as u32, (s * 100.0) as u32], &|| winter::cap(w, radius, deep, s, nth as u32))
        });
        g.on_ice(move |w| {
            let (s, w) = (scale_ice(), w.clamp(16.0, 4096.0));
            keep_ice([w as u32, 0, 0, u32::MAX, (s * 100.0) as u32], &|| winter::icicles(w, s, 1))
        });
    }

    /// Another look, or none.
    pub fn choose(&mut self, look: Look, ui: &MainWindow) {
        let g = ui.global::<Shown>();
        if look != Look::Off && self.look == Look::Off {
            // The flakes are 4 to 13 pixels across, the crystals up to 22.
            let s = ui.window().scale_factor();
            let dot = winter::dot((14.0 * s) as u32);
            let levels = (0..LEVELS).map(|i| {
                let mut p = dot.clone();
                p.rgba.chunks_mut(4).for_each(|c| c[3] = (usize::from(c[3]) * i / (LEVELS - 1)) as u8);
                image(&p)
            });
            g.set_dot_levels(ModelRc::new(VecModel::from_iter(levels)));
            g.set_crystal_kinds(ModelRc::new(VecModel::from_iter((0..winter::CRYSTALS).map(|k| image(&winter::crystal(k, (22.0 * s) as u32))))));
        }
        (self.look, self.bits, self.moved, self.last) = (look, Bits::default(), 0.0, None);
        g.set_look(look as i32);
        g.set_lights(Image::default());
        self.draw(ui);
    }

    pub fn on(&self) -> bool {
        self.look != Look::Off
    }

    /// Not moving for now: what comes after isn't made up for.
    pub fn rest(&mut self, ui: &MainWindow) {
        self.timer.stop();
        self.last = None;
        // A larger window has room for more.
        if self.on() && self.size != size(ui) {
            self.draw(ui);
        }
    }

    pub fn knock(&mut self, x: f32, y: f32, w: f32) {
        self.bits.knock(x, y, w);
    }

    /// Moves everything on to now.
    pub fn step(&mut self, ui: &MainWindow) {
        let dt = self.last.replace(Instant::now()).map_or(0.0, |t| t.elapsed().as_secs_f32().min(0.1));
        self.moved += dt;
        self.bits.step(dt);
        self.draw(ui);
    }

    fn draw(&mut self, ui: &MainWindow) {
        let g = ui.global::<Shown>();
        g.set_now(self.moved);
        g.set_fallen(0.6 + 0.4 * (self.moved / FALLS).min(1.0));
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        self.size = size(ui);
        let (w, h) = self.size;
        winter::falling(self.look, Layer::Behind, t, w, h, &mut self.flakes);
        self.behind.fill(&self.flakes);
        winter::falling(self.look, Layer::Front, t, w, h, &mut self.flakes);
        self.flakes.extend(self.bits.flakes());
        self.front.fill(&self.flakes);
        if self.look == Look::Lights && self.steps % 2 == 0 && w > 0.0 {
            let high = ((LIGHTS as f32 * h / w) as u32).clamp(60, 320);
            g.set_lights(image(&winter::lights(t, w, LIGHTS, high, 1.0)));
        }
        self.steps = self.steps.wrapping_add(1);
    }
}

/// The window's inside, as Slint measures it.
fn size(ui: &MainWindow) -> (f32, f32) {
    let (size, s) = (ui.window().size(), ui.window().scale_factor());
    (size.width as f32 / s, size.height as f32 / s)
}

/// One of VRV's windows is the one in use.
pub fn in_front() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut of = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut of)) };
    of == std::process::id()
}

/// Windows shows animations (Settings > Accessibility > Visual effects).
pub fn animations() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut on = windows::core::BOOL(1);
    let asked = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    asked.is_err() || on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_used_again() {
        let mut s = Sheet::default();
        let one = |x: f32, a: f32, kind| Flake { x, y: 10.0, r: 4.0, a, turn: 0.0, kind };
        s.fill(&[one(10.0, 1.0, Kind::Dot), one(20.0, 0.5, Kind::Crystal(2)), one(30.0, 0.01, Kind::Dot)]);
        let row = |r: &Rows, i| r.all.row_data(i).unwrap();
        assert_eq!((s.dots.all.row_count(), s.crystals.all.row_count()), (2, 1));
        assert_eq!((row(&s.dots, 0).x, row(&s.dots, 0).size, row(&s.dots, 0).level, row(&s.dots, 1).level), (6.0, 8.0, 11, 0));
        assert_eq!((row(&s.crystals, 0).kind, row(&s.crystals, 0).level), (2, 6));
        // Fewer: the others stay, but aren't seen.
        s.fill(&[one(50.0, 1.0, Kind::Dot)]);
        assert_eq!((s.dots.all.row_count(), row(&s.dots, 0).x, row(&s.dots, 1).size, row(&s.crystals, 0).size), (2, 46.0, 0.0, 0.0));
    }
}
