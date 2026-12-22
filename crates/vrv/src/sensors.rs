//! How hard this PC works, for the player's stats: the processor's load and
//! clock, the graphics card's load and temperature, as the Task Manager shows
//! them, whoever made the card. A processor's temperature only a driver can
//! read, and Windows has none that gives it out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What it does right now, as far as that's known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pc {
    /// The processor: percent and GHz.
    pub load: Option<f64>,
    pub clock: Option<f64>,
    /// The graphics card: its name, percent and °C.
    pub card: String,
    pub card_load: Option<f64>,
    pub card_heat: Option<f64>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Measures once a second in the background while it's wanted.
#[derive(Default)]
pub struct Watch {
    wanted: Arc<AtomicBool>,
    said: Arc<Mutex<Pc>>,
    started: bool,
}

impl Watch {
    /// The thread starts the first time it's wanted, and rests otherwise.
    pub fn want(&mut self, on: bool) {
        self.wanted.store(on, Ordering::Relaxed);
        if on && !self.started {
            let (wanted, said) = (self.wanted.clone(), self.said.clone());
            self.started = std::thread::Builder::new()
                .name("vrv-sensors".into())
                .spawn(move || {
                    let sensors = Sensors::default();
                    loop {
                        if wanted.load(Ordering::Relaxed) {
                            let new = sensors.read();
                            *lock(&said) = new;
                        }
                        std::thread::sleep(Duration::from_secs(1));
                    }
                })
                .is_ok();
        }
    }

    pub fn now(&self) -> Pc {
        lock(&self.said).clone()
    }
}

/// Not measured more often than this.
const EVERY: Duration = Duration::from_millis(900);
/// The counters count from one look to the next: after this long without one
/// it would be an average of all that time.
const OLD: Duration = Duration::from_secs(10);

struct Now {
    gauge: imp::Gauge,
    at: Instant,
    said: Pc,
}

/// Measures while someone asks, and never by itself.
#[derive(Default)]
pub struct Sensors {
    now: Mutex<Option<Now>>,
}

impl Sensors {
    /// Takes a moment the first time.
    pub fn read(&self) -> Pc {
        let mut n = lock(&self.now);
        if n.as_ref().is_none_or(|n| n.at.elapsed() > OLD) {
            let Some(gauge) = imp::Gauge::open() else { return Pc::default() };
            std::thread::sleep(Duration::from_millis(300));
            *n = Some(Now { gauge, at: Instant::now() - EVERY, said: Pc::default() });
        }
        let Some(s) = n.as_mut() else { return Pc::default() };
        if s.at.elapsed() >= EVERY {
            (s.said, s.at) = (s.gauge.look(), Instant::now());
        }
        s.said.clone()
    }
}

/// "pid_1234_luid_0x00000000_0x0000BFEE_phys_0_eng_3_engtype_3D": the card,
/// and which of its parts.
fn part(instance: &str) -> Option<(u64, &str)> {
    let mut p = instance.split_once("luid_")?.1.splitn(3, '_');
    let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    let card = hex(p.next()?)? << 32 | hex(p.next()?)?;
    Some((card, p.next()?.split_once("_engtype")?.0))
}

/// Each card's busiest part, with everything that uses it added up. That's
/// what the Task Manager calls the card's load: its parts work side by side.
fn busiest<'a>(all: impl Iterator<Item = (&'a str, f64)>) -> std::collections::HashMap<u64, f64> {
    let mut parts = std::collections::HashMap::<(u64, &str), f64>::new();
    for (name, v) in all.filter(|x| x.1.is_finite()) {
        if let Some(p) = part(name) {
            *parts.entry(p).or_default() += v;
        }
    }
    let mut cards = std::collections::HashMap::<u64, f64>::new();
    for ((card, _), v) in parts {
        let c = cards.entry(card).or_default();
        *c = c.max(v).min(100.0);
    }
    cards
}

mod imp {
    use super::Pc;
    use windows_sys::Wdk::Graphics::Direct3D::{
        D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERREGISTRYINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo,
        KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERREGISTRYINFO,
    };
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhGetFormattedCounterValue, PdhOpenQueryW,
    };

    /// PDH_FMT_NOCAP100 of pdh.h: a processor above its marked clock is at more
    /// than 100 percent of it.
    const NOT_CAPPED: u32 = 0x8000;

    pub struct Gauge {
        query: PDH_HQUERY,
        /// The processor's load, its clock as marked, and how far it is from
        /// that now, in percent.
        load: PDH_HCOUNTER,
        marked: PDH_HCOUNTER,
        pace: PDH_HCOUNTER,
        cards: PDH_HCOUNTER,
    }

    // SAFETY: handles, used from one thread at a time (`&mut self`).
    unsafe impl Send for Gauge {}

    impl Gauge {
        pub fn open() -> Option<Gauge> {
            let mut query: PDH_HQUERY = std::ptr::null_mut();
            // SAFETY: a valid place to write to.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            let add = |path: &str| {
                let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
                let mut c: PDH_HCOUNTER = std::ptr::null_mut();
                // SAFETY: the query is open, the text ends with a 0. What
                // this PC doesn't have stays empty.
                unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut c) };
                c
            };
            let g = Gauge {
                query,
                load: add(r"\Processor Information(_Total)\% Processor Utility"),
                marked: add(r"\Processor Information(_Total)\Processor Frequency"),
                pace: add(r"\Processor Information(_Total)\% Processor Performance"),
                cards: add(r"\GPU Engine(*)\Utilization Percentage"),
            };
            // SAFETY: as above. The first look: it counts from here on.
            unsafe { PdhCollectQueryData(query) };
            Some(g)
        }

        fn one(&self, c: PDH_HCOUNTER) -> Option<f64> {
            if c.is_null() {
                return None;
            }
            let mut v = PDH_FMT_COUNTERVALUE::default();
            // SAFETY: a counter of the open query, and a place for its value,
            // which is the kind asked for.
            unsafe { (PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE | NOT_CAPPED, std::ptr::null_mut(), &mut v) == 0 && v.CStatus <= 1).then(|| v.Anonymous.doubleValue) }.filter(|v| v.is_finite())
        }

        fn loads(&self) -> std::collections::HashMap<u64, f64> {
            let (mut size, mut count) = (0u32, 0u32);
            // SAFETY: first it only says how much room it needs, then it
            // fills that much; the names lie behind the items.
            unsafe {
                if self.cards.is_null() || PdhGetFormattedCounterArrayW(self.cards, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
                    return Default::default();
                }
                let mut room = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); size as usize / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>() + 1];
                if PdhGetFormattedCounterArrayW(self.cards, PDH_FMT_DOUBLE, &mut size, &mut count, room.as_mut_ptr()) != 0 {
                    return Default::default();
                }
                let all: Vec<(String, f64)> = room
                    .iter()
                    .take(count as usize)
                    .filter(|i| !i.szName.is_null() && i.FmtValue.CStatus <= 1)
                    .map(|i| {
                        let len = (0..512).take_while(|n| *i.szName.add(*n) != 0).count();
                        (String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len)), i.FmtValue.Anonymous.doubleValue)
                    })
                    .collect();
                super::busiest(all.iter().map(|(n, v)| (n.as_str(), *v)))
            }
        }

        pub fn look(&mut self) -> Pc {
            // SAFETY: the query is open.
            unsafe { PdhCollectQueryData(self.query) };
            let clock = self.one(self.marked).zip(self.one(self.pace)).map(|(mhz, pace)| mhz * pace / 100_000.0);
            let loads = self.loads();
            // The one at work, if there are several; one that tells its
            // temperature before one that's built into the processor.
            let card = cards().into_iter().map(|(id, name, heat)| (loads.get(&id).copied(), name, heat)).max_by(|a, b| a.2.is_some().cmp(&b.2.is_some()).then(a.0.unwrap_or(0.0).total_cmp(&b.0.unwrap_or(0.0))));
            let (card_load, card, card_heat) = card.unwrap_or_default();
            Pc { load: self.one(self.load).map(|l| l.clamp(0.0, 100.0)), clock: clock.filter(|c| *c > 0.1), card, card_load, card_heat }
        }
    }

    impl Drop for Gauge {
        fn drop(&mut self) {
            // SAFETY: the query was opened.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    /// The graphics cards: which, their names, and their temperature (the
    /// driver says it to Windows since 2018).
    fn cards() -> Vec<(u64, String, Option<f64>)> {
        let mut out = Vec::new();
        // SAFETY: each question gets a place of the size it says.
        unsafe {
            let mut all = D3DKMT_ENUMADAPTERS2::default();
            if D3DKMTEnumAdapters2(&mut all) != 0 || all.NumAdapters == 0 {
                return out;
            }
            let mut room = vec![D3DKMT_ADAPTERINFO::default(); all.NumAdapters as usize];
            all.pAdapters = room.as_mut_ptr();
            if D3DKMTEnumAdapters2(&mut all) != 0 {
                return out;
            }
            for a in room.iter().take(all.NumAdapters as usize) {
                let ask = |kind, to: *mut core::ffi::c_void, size: usize| {
                    let mut q = D3DKMT_QUERYADAPTERINFO { hAdapter: a.hAdapter, Type: kind, pPrivateDriverData: to, PrivateDriverDataSize: size as u32 };
                    D3DKMTQueryAdapterInfo(&mut q) == 0
                };
                let mut about = D3DKMT_ADAPTERREGISTRYINFO::default();
                let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
                let named = ask(KMTQAITYPE_ADAPTERREGISTRYINFO, (&raw mut about).cast(), size_of_val(&about));
                let told = ask(KMTQAITYPE_ADAPTERPERFDATA, (&raw mut perf).cast(), size_of_val(&perf));
                D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
                let name = &about.AdapterString;
                let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())]);
                // Windows' own, which draws with the processor.
                if !named || name.is_empty() || name.starts_with("Microsoft Basic") {
                    continue;
                }
                let id = u64::from(a.AdapterLuid.HighPart as u32) << 32 | u64::from(a.AdapterLuid.LowPart);
                // In tenths of a degree; 0 from one that doesn't tell.
                out.push((id, name, (told && perf.Temperature > 0).then(|| f64::from(perf.Temperature) / 10.0)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cards_load_is_its_busiest_part() {
        let name = |pid: u32, card: &str, eng: u32, kind: &str| format!("pid_{pid}_luid_0x00000000_0x{card}_phys_0_eng_{eng}_engtype_{kind}");
        let all = [(name(1, "0000BFEE", 0, "3D"), 20.0), (name(2, "0000BFEE", 0, "3D"), 15.0), (name(1, "0000BFEE", 5, "VideoDecode"), 30.0), (name(3, "0000BFEE", 0, "3D"), f64::NAN), (name(1, "00001234", 1, "3D"), 80.0), (name(2, "00001234", 1, "3D"), 60.0), ("nonsense".into(), 99.0)];
        let b = busiest(all.iter().map(|(n, v)| (n.as_str(), *v)));
        assert_eq!((b.len(), b[&0xBFEE], b[&0x1234]), (2, 35.0, 100.0));
    }

    #[test]
    fn this_pc() {
        let s = Sensors::default();
        let a = s.read();
        println!("{a:?}");
        assert!(a.load.is_some_and(|l| (0.0..=100.0).contains(&l)) && a.clock.is_some_and(|c| (0.2..10.0).contains(&c)), "{a:?}");
        // Within a second it's the same look.
        assert_eq!(s.read(), a);
    }
}
