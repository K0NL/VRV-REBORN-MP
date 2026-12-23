//! How hard this PC works, for the player's stats: the processor's load and
//! clock, the graphics card's load and temperature, as the Task Manager shows
//! them, whoever made the card; and what they draw, where Windows or NVIDIA's
//! driver measures it. A processor's temperature only a driver can read, and
//! Windows has none that gives it out.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What it does right now, as far as that's known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pc {
    /// The processor: percent, GHz and watts.
    pub load: Option<f64>,
    pub clock: Option<f64>,
    pub draw: Option<f64>,
    /// The graphics card: its name, percent, °C and watts.
    pub card: String,
    pub card_load: Option<f64>,
    pub card_heat: Option<f64>,
    pub card_draw: Option<f64>,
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
                        } else {
                            sensors.rest();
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

    /// Nobody looks any more: nothing stays open.
    pub fn rest(&self) {
        *lock(&self.now) = None;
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

/// What the whole processor draws, in watts, from the parts Windows tells of in
/// milliwatts: "RAPL_Package0_PKG" is the whole, "RAPL_Package0_Core3_CORE" one
/// core. Some PCs have two processors.
fn whole<'a>(all: impl Iterator<Item = (&'a str, f64)>) -> Option<f64> {
    let each: Vec<f64> = all.filter(|(n, v)| n.to_ascii_uppercase().ends_with("_PKG") && v.is_finite() && *v > 0.0).map(|x| x.1 / 1000.0).collect();
    (!each.is_empty()).then(|| each.iter().sum())
}

mod imp {
    use std::ffi::c_void;

    use super::Pc;
    use windows_sys::Wdk::Graphics::Direct3D::{
        D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERADDRESS, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERREGISTRYINFO, D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo,
        KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERREGISTRYINFO,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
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
        /// What the processor measures itself drawing (its makers call that
        /// RAPL), which Windows passes on.
        draws: PDH_HCOUNTER,
        meter: Option<Meter>,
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
                draws: add(r"\Energy Meter(*)\Power"),
                meter: Meter::open(),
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

        /// A counter for many things: each one's name and value.
        fn all(&self, c: PDH_HCOUNTER) -> Vec<(String, f64)> {
            let (mut size, mut count) = (0u32, 0u32);
            // SAFETY: first it only says how much room it needs, then it
            // fills that much; the names lie behind the items.
            unsafe {
                if c.is_null() || PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
                    return Vec::new();
                }
                let mut room = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); size as usize / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>() + 1];
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &mut size, &mut count, room.as_mut_ptr()) != 0 {
                    return Vec::new();
                }
                room.iter()
                    .take(count as usize)
                    .filter(|i| !i.szName.is_null() && i.FmtValue.CStatus <= 1)
                    .map(|i| {
                        let len = (0..512).take_while(|n| *i.szName.add(*n) != 0).count();
                        (String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len)), i.FmtValue.Anonymous.doubleValue)
                    })
                    .collect()
            }
        }

        pub fn look(&mut self) -> Pc {
            // SAFETY: the query is open.
            unsafe { PdhCollectQueryData(self.query) };
            let clock = self.one(self.marked).zip(self.one(self.pace)).map(|(mhz, pace)| mhz * pace / 100_000.0);
            let (loads, draws) = (self.all(self.cards), self.all(self.draws));
            let loads = super::busiest(loads.iter().map(|(n, v)| (n.as_str(), *v)));
            // The one at work, if there are several; one that tells its
            // temperature before one that's built into the processor.
            let load = |c: &Card| loads.get(&c.id).copied();
            let card = cards(self.meter.as_ref()).into_iter().max_by(|a, b| a.heat.is_some().cmp(&b.heat.is_some()).then(load(a).unwrap_or(0.0).total_cmp(&load(b).unwrap_or(0.0))));
            Pc {
                load: self.one(self.load).map(|l| l.clamp(0.0, 100.0)),
                clock: clock.filter(|c| *c > 0.1),
                draw: super::whole(draws.iter().map(|(n, v)| (n.as_str(), *v))),
                card_load: card.as_ref().and_then(load),
                card_heat: card.as_ref().and_then(|c| c.heat),
                card_draw: card.as_ref().and_then(|c| c.draw),
                card: card.map(|c| c.name).unwrap_or_default(),
            }
        }
    }

    impl Drop for Gauge {
        fn drop(&mut self) {
            // SAFETY: the query was opened.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    /// What NVIDIA's cards draw, from the library that comes with their driver
    /// (nvml.dll). Windows itself knows it only as a share of a limit it
    /// doesn't name. Open only while someone looks: a laptop's card couldn't
    /// go to sleep.
    struct Meter {
        card: unsafe extern "C" fn(*const u8, *mut *mut c_void) -> i32,
        power: unsafe extern "C" fn(*mut c_void, *mut u32) -> i32,
        end: unsafe extern "C" fn() -> i32,
    }

    impl Meter {
        fn open() -> Option<Meter> {
            let file: Vec<u16> = "nvml.dll\0".encode_utf16().collect();
            // SAFETY: the driver's library, from Windows' own folder; the
            // functions have the shapes NVIDIA documents.
            unsafe {
                let library = LoadLibraryExW(file.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if library.is_null() {
                    return None;
                }
                let find = |name: &std::ffi::CStr| GetProcAddress(library, name.as_ptr().cast());
                let start: unsafe extern "C" fn() -> i32 = std::mem::transmute(find(c"nvmlInit_v2")?);
                let meter = Meter {
                    card: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*const u8, *mut *mut c_void) -> i32>(find(c"nvmlDeviceGetHandleByPciBusId_v2")?),
                    power: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>(find(c"nvmlDeviceGetPowerUsage")?),
                    end: std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn() -> i32>(find(c"nvmlShutdown")?),
                };
                if start() != 0 {
                    // Nothing was opened that would have to be closed.
                    std::mem::forget(meter);
                    return None;
                }
                Some(meter)
            }
        }

        /// In watts, for the card at this place on the bus.
        fn watts(&self, at: &D3DKMT_ADAPTERADDRESS) -> Option<f64> {
            let place = format!("00000000:{:02X}:{:02X}.{:X}\0", at.BusNumber, at.DeviceNumber, at.FunctionNumber);
            let (mut card, mut milliwatts) = (std::ptr::null_mut(), 0);
            // SAFETY: a text with its end, and places to write to.
            unsafe { ((self.card)(place.as_ptr(), &mut card) == 0 && (self.power)(card, &mut milliwatts) == 0).then(|| f64::from(milliwatts) / 1000.0) }
        }
    }

    impl Drop for Meter {
        fn drop(&mut self) {
            // SAFETY: it was opened, and is closed once.
            unsafe { (self.end)() };
        }
    }

    /// A graphics card, as far as it and its driver tell.
    struct Card {
        id: u64,
        name: String,
        heat: Option<f64>,
        draw: Option<f64>,
    }

    /// The graphics cards. Their temperature the driver says to Windows since
    /// 2018.
    fn cards(meter: Option<&Meter>) -> Vec<Card> {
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
                let mut at = D3DKMT_ADAPTERADDRESS::default();
                let placed = ask(KMTQAITYPE_ADAPTERADDRESS, (&raw mut at).cast(), size_of_val(&at));
                D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
                let name = &about.AdapterString;
                let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())]);
                // Windows' own, which draws with the processor.
                if !named || name.is_empty() || name.starts_with("Microsoft Basic") {
                    continue;
                }
                let id = u64::from(a.AdapterLuid.HighPart as u32) << 32 | u64::from(a.AdapterLuid.LowPart);
                // In tenths of a degree; 0 from one that doesn't tell.
                let heat = (told && perf.Temperature > 0).then(|| f64::from(perf.Temperature) / 10.0);
                out.push(Card { id, name, heat, draw: meter.filter(|_| placed).and_then(|m| m.watts(&at)) });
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
    fn a_processor_draws_what_its_package_draws() {
        let one = [("RAPL_Package0_Core0_CORE", 744.8), ("RAPL_Package0_Core1_CORE", 1242.6), ("RAPL_Package0_PKG", 30826.2), ("_Total", 0.0)];
        assert_eq!(whole(one.into_iter()), Some(30.8262));
        let two = [("RAPL_Package0_PKG", 20000.0), ("rapl_package1_pkg", 15000.0), ("RAPL_Package0_DRAM", 4000.0)];
        assert_eq!(whole(two.into_iter()), Some(35.0));
        assert_eq!(whole([("RAPL_Package0_PKG", f64::NAN), ("_Total", 5.0)].into_iter()), None);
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
