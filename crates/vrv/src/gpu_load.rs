//! GPU utilisation for the engine's overload guard: Veyra 2.2.3's sampler
//! (src/ui/bridge/Status.cpp), here in Rust. Once a second it reads the
//! "\GPU Engine(*)\Utilization Percentage" performance counters (PDH), adds
//! each engine node up over all processes and takes the busiest node, as Task
//! Manager does. (Upstream issue #435: adding up every node of one engine type
//! read 95-100 % on an idle 4090.) VRV takes the busiest node of any adapter;
//! a busy second GPU can only make the guard more careful.
//!
//! The engine holds a Realtime GPU priority at High while utilisation stays at
//! 92 % or more, so other programs and the desktop keep running. The sampler
//! only works while Realtime may be in effect; otherwise its thread sleeps and
//! the value is unknown.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};

const UNKNOWN: f64 = -1.0;

#[derive(Default)]
pub struct GpuLoad {
    wanted: Arc<AtomicBool>,
    value: Arc<AtomicU64>,
    started: bool,
}

impl GpuLoad {
    /// Sample (on) or rest (off). The thread starts the first time it is wanted.
    pub fn want(&mut self, on: bool) {
        if on && !self.started {
            self.started = true;
            self.value.store(UNKNOWN.to_bits(), Ordering::Relaxed);
            let (wanted, value) = (self.wanted.clone(), self.value.clone());
            let spawned = std::thread::Builder::new().name("vrv-gpu-load".into()).spawn(move || sample(&wanted, &value));
            if spawned.is_err() {
                self.started = false;
                return;
            }
        }
        self.wanted.store(on, Ordering::Relaxed);
    }

    /// The busiest GPU engine node's utilisation in percent; None while unknown.
    pub fn percent(&self) -> Option<f64> {
        if !self.started {
            return None;
        }
        let v = f64::from_bits(self.value.load(Ordering::Relaxed));
        (v >= 0.0).then_some(v)
    }
}

fn sample(wanted: &AtomicBool, value: &AtomicU64) {
    let unknown = || value.store(UNKNOWN.to_bits(), Ordering::Relaxed);
    let mut query: PDH_HQUERY = std::ptr::null_mut();
    let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
    let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage".encode_utf16().chain(Some(0)).collect();
    // SAFETY: out pointers to locals; the path is NUL-terminated UTF-16. The
    // query lives as long as this thread (the life of the app).
    unsafe {
        if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
            return;
        }
        if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 {
            crate::app::tlog("gpu load: GPU engine counters unavailable");
            return;
        }
    }
    // Rate counters need two collections; the first after a rest is a primer.
    let mut primed = false;
    let mut buf: Vec<u64> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if !wanted.load(Ordering::Relaxed) {
            primed = false;
            unknown();
            continue;
        }
        // SAFETY: query from PdhOpenQueryW above.
        if unsafe { PdhCollectQueryData(query) } != 0 {
            continue;
        }
        if !primed {
            primed = true;
            continue;
        }
        match busiest(counter, &mut buf) {
            Some(v) => value.store(v.to_bits(), Ordering::Relaxed),
            None => unknown(),
        }
    }
}

/// The busiest engine node in percent, from the counter's latest two samples.
fn busiest(counter: PDH_HCOUNTER, buf: &mut Vec<u64>) -> Option<f64> {
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: size query with a null buffer, as PDH documents.
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, std::ptr::null_mut()) } != PDH_MORE_DATA {
        return None;
    }
    // u64 storage keeps the items (which hold f64 values) 8-byte aligned.
    buf.clear();
    buf.resize((bytes as usize).div_ceil(8), 0);
    let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    // SAFETY: the buffer holds `bytes` bytes, as PDH asked for.
    if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, items) } != 0 {
        return None;
    }
    // SAFETY: PDH filled `count` items (their names point into the same buffer).
    let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
    let mut by_node: HashMap<String, f64> = HashMap::new();
    for it in items {
        let status = it.FmtValue.CStatus;
        if (status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA) || it.szName.is_null() {
            continue;
        }
        // SAFETY: a NUL-terminated instance name inside the buffer.
        let name = unsafe {
            let mut n = 0;
            while *it.szName.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n)).to_lowercase()
        };
        // pid_<n>_luid_0x<high>_0x<low>_phys_<p>_eng_<e>_engtype_<type>: one
        // node is everything from "luid_" on, added up over the processes.
        let node = name.find("luid_").map_or(name.as_str(), |i| &name[i..]).to_string();
        // SAFETY: PDH_FMT_DOUBLE fills the double member.
        *by_node.entry(node).or_default() += unsafe { it.FmtValue.Anonymous.doubleValue };
    }
    if by_node.is_empty() {
        return None;
    }
    Some(by_node.values().fold(0.0f64, |a, &b| a.max(b)).clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::GpuLoad;
    use std::time::{Duration, Instant};

    /// Reads the real counters of this PC (no GPU work of its own).
    #[test]
    fn reads_gpu_engine_counters() {
        let mut g = GpuLoad::default();
        assert_eq!(g.percent(), None, "nothing before the sampler runs");
        g.want(true);
        let start = Instant::now();
        let mut got = None;
        while start.elapsed() < Duration::from_secs(8) && got.is_none() {
            std::thread::sleep(Duration::from_millis(250));
            got = g.percent();
        }
        let v = got.expect("a GPU utilisation value within 8 s");
        assert!((0.0..=100.0).contains(&v), "{v}");
        println!("busiest GPU engine node: {v:.1} %");
        g.want(false);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) && g.percent().is_some() {
            std::thread::sleep(Duration::from_millis(250));
        }
        assert_eq!(g.percent(), None, "unknown again while resting");
    }
}
