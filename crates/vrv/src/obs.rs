//! Whether OBS is running: Veyra 2.2.3's "OBS compatibility: Automatic" rule
//! for the GPU priority (QmlPlayerBridge::applyCoRunningCap), here in Rust.
//! While OBS runs, VRV asks for High at most, never Realtime. Veyra measured
//! it (2026-11-29): with the GPU fully loaded, Realtime held other programs at
//! 13-17 fps where High left them at 290-320, and OBS composes and encodes on
//! the same GPU. The process names are Veyra's (gfx/PresentationHooks.h).
//!
//! A look at the process list takes a few milliseconds, so the regular looks
//! run on a thread of their own, as Veyra's do.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

const NAMES: [&str; 3] = ["obs64.exe", "obs32.exe", "obs.exe"];

/// Looks for OBS every 2 s while wanted.
#[derive(Default)]
pub struct Watch {
    wanted: Arc<AtomicBool>,
    seen: Arc<AtomicBool>,
    started: bool,
}

impl Watch {
    /// Watch (on) or rest (off). Turning it on looks once straight away, on
    /// the calling thread, so the answer is current from the start; the
    /// thread starts the first time it is wanted.
    pub fn want(&mut self, on: bool) {
        if on && !self.wanted.load(Ordering::Relaxed) {
            self.seen.store(running(), Ordering::Relaxed);
        }
        if on && !self.started {
            self.started = true;
            let (wanted, seen) = (self.wanted.clone(), self.seen.clone());
            let spawned = std::thread::Builder::new().name("vrv-obs-watch".into()).spawn(move || watch(&wanted, &seen));
            if spawned.is_err() {
                // The answer from just now stands; it is not updated.
                self.started = false;
            }
        }
        self.wanted.store(on, Ordering::Relaxed);
    }

    /// Whether OBS was running at the latest look; false while resting.
    pub fn running(&self) -> bool {
        self.wanted.load(Ordering::Relaxed) && self.seen.load(Ordering::Relaxed)
    }
}

fn watch(wanted: &AtomicBool, seen: &AtomicBool) {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        if wanted.load(Ordering::Relaxed) {
            seen.store(running(), Ordering::Relaxed);
        }
    }
}

/// One look at the process list.
fn running() -> bool {
    // SAFETY: a process snapshot, closed below; the entry's size is set as
    // Process32FirstW requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more && !found {
            found = is_obs(&entry.szExeFile);
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

fn is_obs(exe: &[u16]) -> bool {
    let len = exe.iter().position(|&c| c == 0).unwrap_or(exe.len());
    let name = String::from_utf16_lossy(&exe[..len]);
    NAMES.iter().any(|n| name.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0, 0x41]).collect()
    }

    #[test]
    fn names() {
        assert!(is_obs(&wide("obs64.exe")) && is_obs(&wide("OBS64.EXE")) && is_obs(&wide("obs.exe")));
        assert!(!is_obs(&wide("obs64.exe.bak")) && !is_obs(&wide("jobs.exe")) && !is_obs(&wide("")));
    }

    /// Runs on this PC's real process list (whatever it holds).
    #[test]
    fn watch_answers_at_once_and_rests() {
        let mut w = Watch::default();
        assert!(!w.running(), "nothing before it is wanted");
        let start = std::time::Instant::now();
        let now = running();
        println!("OBS running: {now} (one look: {:?})", start.elapsed());
        w.want(true);
        assert_eq!(w.running(), now, "turning it on looks straight away");
        w.want(false);
        assert!(!w.running(), "false while resting");
    }
}
