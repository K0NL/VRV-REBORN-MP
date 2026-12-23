//! What else the graphics card has to do, for "Settings > GPU priority".
//! Ahead of everything ("Realtime") is right only while there's room: on a
//! card that's full, or beside a program that records or streams, the others
//! would come to a stop. So while Realtime is wanted, this looks once a second
//! how busy the card is, and whether another program has it encode video.
//!
//! Windows counts that for every program and every part of every card, in the
//! performance counter "GPU Engine", by names such as
//! `pid_4711_luid_0x00000000_0x0000D3A5_phys_0_eng_7_engtype_VideoEncode`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::System::Performance::{PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW};
use windows::core::{PCWSTR, w};

/// Someone who records counts as recording for so long after the last sign of
/// it: a still picture gives the encoder nothing to do for a moment.
const STILL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    /// Its busiest part, in percent. None: not known yet.
    pub percent: Option<f64>,
    /// Another program has it encode video.
    pub records: bool,
}

/// Looks while it's wanted, on a thread of its own, and rests otherwise.
#[derive(Default)]
pub struct Watch {
    wanted: Arc<AtomicBool>,
    load: Arc<Mutex<Load>>,
    runs: bool,
}

fn lock(m: &Mutex<Load>) -> MutexGuard<'_, Load> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watch {
    pub fn want(&mut self, on: bool) {
        self.wanted.store(on, Ordering::Relaxed);
        if on && !self.runs {
            let (wanted, load) = (self.wanted.clone(), self.load.clone());
            self.runs = std::thread::Builder::new().name("vrv-card".into()).spawn(move || look(&wanted, &load)).is_ok();
        }
    }

    pub fn now(&self) -> Load {
        if self.wanted.load(Ordering::Relaxed) { *lock(&self.load) } else { Load::default() }
    }
}

fn look(wanted: &AtomicBool, load: &Mutex<Load>) {
    let (mut counter, mut recorded) = (None, None::<Instant>);
    loop {
        if wanted.load(Ordering::Relaxed) {
            // The counters are opened anew after a rest: each number is about
            // the time since the last look, and that would be the whole rest.
            let c = match &counter {
                Some(c) => c,
                None => match Counter::open() {
                    Some(c) => counter.insert(c),
                    None => return crate::app::tlog("card: Windows has no such counters here"),
                },
            };
            if let Some(uses) = c.read() {
                if records(&uses, std::process::id()) {
                    recorded = Some(Instant::now());
                }
                *lock(load) = Load { percent: busiest(&uses), records: recorded.is_some_and(|t| t.elapsed() < STILL) };
            }
        } else if counter.take().is_some() {
            (*lock(load), recorded) = (Load::default(), None);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// One program's use of one part of a card.
#[derive(Debug, PartialEq)]
struct Use {
    program: u32,
    /// Which part, of which card.
    part: String,
    encodes: bool,
    percent: f64,
}

impl Use {
    fn of(name: &str, percent: f64) -> Option<Use> {
        let (program, part) = name.strip_prefix("pid_")?.split_once('_')?;
        Some(Use { program: program.parse().ok()?, encodes: part.to_ascii_lowercase().ends_with("engtype_videoencode"), part: part.into(), percent })
    }
}

/// A part is as busy as all its users together; the card as its busiest part.
fn busiest(uses: &[Use]) -> Option<f64> {
    let mut parts: HashMap<&str, f64> = HashMap::new();
    for u in uses {
        *parts.entry(&u.part).or_default() += u.percent;
    }
    parts.into_values().max_by(f64::total_cmp).map(|p| p.min(100.0))
}

fn records(uses: &[Use], me: u32) -> bool {
    uses.iter().any(|u| u.encodes && u.program != me && u.percent > 0.2)
}

/// The counter, for all programs and parts at once.
struct Counter {
    query: PDH_HQUERY,
    it: PDH_HCOUNTER,
}

impl Counter {
    fn open() -> Option<Counter> {
        let mut c = Counter { query: PDH_HQUERY::default(), it: PDH_HCOUNTER::default() };
        // SAFETY: both are written before they're used; `Drop` closes them.
        unsafe {
            (PdhOpenQueryW(PCWSTR::null(), 0, &mut c.query) == 0).then_some(())?;
            // The first look only starts the clock.
            (PdhAddEnglishCounterW(c.query, w!(r"\GPU Engine(*)\Utilization Percentage"), 0, &mut c.it) == 0 && PdhCollectQueryData(c.query) == 0).then_some(c)
        }
    }

    /// What was used since the last look.
    fn read(&self) -> Option<Vec<Use>> {
        let (mut bytes, mut count) = (0, 0);
        // SAFETY: asked twice, as Windows wants it: how much room it takes,
        // then with that room. The names lie in the same room, behind the
        // numbers, each with its end.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            PdhGetFormattedCounterArrayW(self.it, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
            let mut room = vec![0u64; (bytes as usize).div_ceil(8)];
            let items = room.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if bytes == 0 || PdhGetFormattedCounterArrayW(self.it, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items)) != 0 {
                return None;
            }
            // CStatus 0 and 1: the number is good (as before, or new).
            let good = std::slice::from_raw_parts(items, count as usize).iter().filter(|i| i.FmtValue.CStatus <= 1);
            Some(good.filter_map(|i| Use::of(&i.szName.to_string().ok()?, i.FmtValue.Anonymous.doubleValue)).collect())
        }
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // SAFETY: opened by `open`; without a query it does nothing.
        unsafe { PdhCloseQuery(self.query) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(all: &[(&str, f64)]) -> Vec<Use> {
        all.iter().filter_map(|(n, p)| Use::of(n, *p)).collect()
    }

    #[test]
    fn who_does_what() {
        let u = uses(&[
            ("pid_10_luid_0x00000000_0x0000D3A5_phys_0_eng_0_engtype_3D", 30.0),
            ("pid_20_luid_0x00000000_0x0000D3A5_phys_0_eng_0_engtype_3D", 45.0),
            ("pid_20_luid_0x00000000_0x0000D3A5_phys_0_eng_1_engtype_Copy", 60.0),
            // The same part of a second card is another part.
            ("pid_30_luid_0x00000000_0x0001AAAA_phys_0_eng_0_engtype_3D", 50.0),
            ("pid_30_luid_0x00000000_0x0000D3A5_phys_0_eng_7_engtype_VideoEncode", 4.0),
            ("_Total", 100.0),
        ]);
        assert_eq!((u.len(), busiest(&u), busiest(&[])), (5, Some(75.0), None));
        assert!(records(&u, 10) && !records(&u, 30), "one's own encoding doesn't count");
        assert!(!records(&uses(&[("pid_30_luid_0x0_0x1_phys_0_eng_7_engtype_VideoEncode", 0.0)]), 10), "ready to, but not at it");
        assert!(!records(&uses(&[("pid_30_luid_0x0_0x1_phys_0_eng_5_engtype_VideoDecode", 9.0)]), 10));
        assert_eq!(busiest(&uses(&[("pid_1_a", 80.0), ("pid_2_a", 70.0)])), Some(100.0));
    }

    /// Windows' real numbers. They only have to come, and to stop.
    #[test]
    fn it_looks_and_rests() {
        let mut w = Watch::default();
        assert_eq!(w.now(), Load::default());
        w.want(true);
        let begun = Instant::now();
        while w.now().percent.is_none() && begun.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let l = w.now();
        println!("{l:?} after {:.1} s", begun.elapsed().as_secs_f64());
        assert!(l.percent.is_some_and(|p| (0.0..=100.0).contains(&p)));
        w.want(false);
        assert_eq!(w.now(), Load::default());
    }
}
