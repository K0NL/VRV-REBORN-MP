//! While a video plays, the screen stays on, the PC stays awake, and Windows
//! doesn't slow VRV down because its window is covered or another one is in
//! front. Paused or closed, all of that is Windows' business again.
//!
//! The first two are a "power request", as Windows calls it: it can be seen
//! with `powercfg /requests`, with VRV's reason beside it, and it ends with
//! VRV however VRV ends.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest};
use windows::Win32::System::Threading::{
    GetCurrentProcess, POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, REASON_CONTEXT, REASON_CONTEXT_0, SetProcessInformation,
};
use windows::core::{PWSTR, w};

const KEPT: [POWER_REQUEST_TYPE; 2] = [PowerRequestDisplayRequired, PowerRequestSystemRequired];

#[derive(Default)]
pub struct Awake {
    request: Option<HANDLE>,
    on: bool,
}

impl Awake {
    /// Call it as often as you like: only a change does something.
    pub fn keep(&mut self, on: bool) {
        if self.on == on {
            return;
        }
        self.on = on;
        let request = self.request(on);
        let speed = full_speed(on);
        crate::app::tlog(&format!("awake: {on}, screen and PC {request:?}, full speed {speed:?}"));
    }

    fn request(&mut self, on: bool) -> windows::core::Result<()> {
        // SAFETY: the reason is a text of the program's own; the request is
        // closed when this goes.
        unsafe {
            let it = match self.request {
                Some(it) => it,
                None => {
                    let why = REASON_CONTEXT { Version: 0, Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(w!("A video is playing").as_ptr().cast_mut()) } };
                    *self.request.insert(PowerCreateRequest(&why)?)
                }
            };
            for kind in KEPT {
                if on { PowerSetRequest(it, kind)? } else { PowerClearRequest(it, kind)? }
            }
        }
        Ok(())
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.keep(false);
        if let Some(it) = self.request.take() {
            // SAFETY: from PowerCreateRequest, closed once.
            let _ = unsafe { CloseHandle(it) };
        }
    }
}

/// Windows 11 runs programs in the background on slower cores and with
/// coarser timers. With `on` it's told to leave both alone here (each named
/// in the mask, neither in the state); without, to decide by itself (none
/// named).
fn full_speed(on: bool) -> windows::core::Result<()> {
    let say = |mask: u32| {
        let state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: mask, StateMask: 0 };
        // SAFETY: this program's own handle, and the structure that goes with
        // the question.
        unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32) }
    };
    if !on {
        return say(0);
    }
    // Windows 10 doesn't know the timers, and then takes neither.
    say(PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION).or_else(|_| say(PROCESS_POWER_THROTTLING_EXECUTION_SPEED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::GetProcessInformation;

    /// The speed's mask as Windows has it for this program.
    fn mask() -> (u32, u32) {
        let mut s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ..Default::default() };
        // SAFETY: as above, to write into.
        unsafe { GetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw mut s).cast(), size_of_val(&s) as u32) }.unwrap();
        (s.ControlMask, s.StateMask)
    }

    /// Windows counts how often something was asked of a request: taking it
    /// back once more than it was asked for fails.
    #[test]
    fn asked_for_and_taken_back() {
        let mut a = Awake::default();
        a.keep(false);
        assert!(a.request.is_none(), "nothing plays: nothing is asked for");
        a.keep(true);
        a.keep(true);
        let it = a.request.expect("a request");
        assert_eq!(mask(), (PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, 0));
        a.keep(false);
        assert_eq!(mask().0, 0);
        for kind in KEPT {
            // SAFETY: the request is open until `a` goes.
            assert!(unsafe { PowerClearRequest(it, kind) }.is_err(), "taken back already");
        }
        // And again, with the same one.
        a.keep(true);
        assert_eq!(a.request, Some(it));
        // SAFETY: the same.
        assert!(KEPT.iter().all(|k| unsafe { PowerClearRequest(it, *k) }.is_ok()));
    }
}
