//! While a video plays, VRV keeps the screen and the PC awake and asks Windows
//! not to slow it down in the background: Veyra 2.2.3's PlaybackPowerGuard
//! (include/veyra/ui/PlaybackPowerGuard.h), here in Rust.
//!
//! - SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED |
//!   ES_SYSTEM_REQUIRED): no screen saver, display sleep or system sleep while
//!   playing. The request belongs to the calling thread, so it is set and
//!   cleared on the UI thread only.
//! - SetProcessInformation(ProcessPowerThrottling): opt out of EcoQoS
//!   execution-speed and timer-resolution throttling, which Windows 11 applies
//!   to a process whose window is in the background or covered (Veyra's field
//!   log 2026-10-04: 60 -> ~22 fps until the window had focus again). Back to
//!   the system's policy when playback pauses or stops, so an idle VRV is
//!   throttled as usual.
//!
//! "Playing" is Veyra's rule: running, not failed, transport Playing.

use std::ffi::c_void;

use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};

#[derive(Default)]
pub struct PlaybackPower {
    active: bool,
}

impl PlaybackPower {
    /// Call on the UI thread whenever playback may have started or stopped.
    pub fn set_playing(&mut self, playing: bool) {
        if playing == self.active {
            return;
        }
        let flags = ES_CONTINUOUS | if playing { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { 0 };
        // SAFETY: flags only; returns the previous state, 0 on failure.
        if unsafe { SetThreadExecutionState(flags) } == 0 {
            crate::app::tlog(&format!("playback power: SetThreadExecutionState failed ({})", std::io::Error::last_os_error()));
            return;
        }
        self.active = playing;
        let mask = throttle(playing);
        crate::app::tlog(&format!(
            "playback power: {} display/system request; power throttling {}",
            if playing { "holding" } else { "released" },
            match mask {
                Some(m) if playing => format!("off for playback (control mask {m:#x})"),
                Some(_) => "back to the system policy".into(),
                None => format!("unchanged: {}", std::io::Error::last_os_error()),
            }
        ));
    }
}

impl Drop for PlaybackPower {
    fn drop(&mut self) {
        self.set_playing(false);
    }
}

/// Sets this process's power-throttling opt-out; returns the control mask
/// Windows accepted (None if it refused).
fn throttle(playing: bool) -> Option<u32> {
    let set = |mask: u32| {
        let state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: mask, StateMask: 0 };
        // SAFETY: the documented struct and size for ProcessPowerThrottling;
        // GetCurrentProcess is a pseudo handle that needs no closing.
        let ok = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                &state as *const PROCESS_POWER_THROTTLING_STATE as *const c_void,
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        } != 0;
        ok.then_some(mask)
    };
    if !playing {
        // Control mask 0: the system decides again.
        return set(0);
    }
    // Controlled bits with their state bits clear = never throttle these.
    // Windows 10 before 21H2 rejects the timer bit, and with it the whole call.
    set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION)
        .or_else(|| set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Power::EXECUTION_STATE;
    use windows_sys::Win32::System::Threading::GetProcessInformation;

    fn throttling_now() -> PROCESS_POWER_THROTTLING_STATE {
        let mut s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
        // SAFETY: valid out struct of the documented size.
        let ok = unsafe {
            GetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                &mut s as *mut PROCESS_POWER_THROTTLING_STATE as *mut c_void,
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        assert_ne!(ok, 0, "GetProcessInformation: {}", std::io::Error::last_os_error());
        s
    }

    /// The thread's current execution state (setting ES_CONTINUOUS alone
    /// would clear it, so read it by setting it to what it already is).
    fn execution_state(expect_held: bool) -> EXECUTION_STATE {
        let keep = ES_CONTINUOUS | if expect_held { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { 0 };
        // SAFETY: flags only.
        unsafe { SetThreadExecutionState(keep) }
    }

    #[test]
    fn holds_and_releases_on_this_thread_and_process() {
        let mut p = PlaybackPower::default();
        p.set_playing(true);
        assert!(p.active);
        let held = execution_state(true);
        assert_eq!(held & (ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED), ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED, "display and system held: {held:#x}");
        let t = throttling_now();
        assert_ne!(t.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0, "execution speed controlled: {:#x}", t.ControlMask);
        assert_eq!(t.StateMask, 0, "and not throttled");

        p.set_playing(false);
        assert!(!p.active);
        let released = execution_state(false);
        assert_eq!(released & (ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED), 0, "released: {released:#x}");
        assert_eq!(throttling_now().ControlMask, 0, "system policy again");
    }
}
