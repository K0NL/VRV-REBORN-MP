//! G-SYNC as NVIDIA's driver tells it: what it says about every screen, and
//! the setting in it that lets VRV use G-SYNC in a window (VRV's full screen
//! is a window without a frame). Written from the headers NVIDIA publishes for
//! this (github.com/NVIDIA/nvapi, MIT licence); the library itself comes with
//! the driver. The driver can take its time: ask it on a thread of your own.

use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Value, json};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFOEXW};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

// ---- the driver's functions and structures

type Handle = *mut c_void;
/// `NvAPI_UnicodeString`.
type Text = [u16; 2048];

/// `NV_GET_VRR_INFO_V1`. The bits, from the lowest on: enabled, possible,
/// requested, indicator, display in VRR mode.
#[repr(C)]
struct VrrInfo {
    version: u32,
    bits: u32,
    reserved: [u32; 4],
}

/// `NV_MONITOR_CAPABILITIES_V1`.
#[repr(C)]
struct Abilities {
    version: u32,
    size: u16,
    kind: u32,
    connector: u32,
    valid: u8,
    data: [u8; 49],
}

/// `NVDRS_APPLICATION_V1`.
#[repr(C)]
struct Program {
    version: u32,
    predefined: u32,
    name: Text,
    friendly: Text,
    launcher: Text,
}

/// `NVDRS_PROFILE_V1`.
#[repr(C)]
struct Profile {
    version: u32,
    name: Text,
    cards: u32,
    predefined: u32,
    programs: u32,
    settings: u32,
}

/// A setting's value; the numbers used here are its first four bytes.
#[repr(C)]
struct Content {
    number: u32,
    rest: [u32; 1024],
}

/// `NVDRS_SETTING_V1`.
#[repr(C)]
struct Setting {
    version: u32,
    name: Text,
    id: u32,
    kind: u32,
    /// Where the value comes from; 0: this very profile.
    place: u32,
    is_predefined: u32,
    has_predefined: u32,
    predefined: Content,
    now: Content,
}

/// A structure of NVIDIA's, empty but for its version, which says its size.
fn blank<T>() -> Box<T> {
    // SAFETY: the structures above are numbers throughout, and begin with the
    // version, 32 bits wide.
    unsafe {
        let mut b: Box<T> = Box::new(std::mem::zeroed());
        *(&raw mut *b).cast::<u32>() = size_of::<T>() as u32 | 1 << 16;
        b
    }
}

macro_rules! driver {
    ($($(#[$note:meta])* $name:ident: $number:literal ($($arg:ty),*);)*) => {
        struct Driver {
            $($(#[$note])* $name: unsafe extern "C" fn($($arg),*) -> i32,)*
        }

        impl Driver {
            /// From Windows' own folder, by the numbers in `nvapi_interface.h`.
            fn load() -> Option<Driver> {
                // SAFETY: the driver's library; each function has the shape
                // NVIDIA's header gives it.
                unsafe {
                    let library = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                    let ask: unsafe extern "C" fn(u32) -> *const c_void = std::mem::transmute(GetProcAddress(library, s!("nvapi_QueryInterface"))?);
                    let find = |number: u32| Some(ask(number)).filter(|f| !f.is_null());
                    let start: unsafe extern "C" fn() -> i32 = std::mem::transmute(find(0x0150_e828)?);
                    if start() != 0 {
                        return None;
                    }
                    Some(Driver { $($name: std::mem::transmute::<*const c_void, unsafe extern "C" fn($($arg),*) -> i32>(find($number)?),)* })
                }
            }
        }
    };
}

driver! {
    screen: 0xae45_7190 (*const c_char, *mut u32);
    vrr: 0xdf8f_da57 (u32, *mut VrrInfo);
    abilities: 0x3b05_c7e1 (u32, *mut Abilities);
    open: 0x0694_d52e (*mut Handle);
    close: 0xdad9_cff8 (Handle);
    load: 0x375d_bd6b (Handle);
    save: 0xfcbc_7e14 (Handle);
    find: 0xeee5_66b2 (Handle, *const Text, *mut Handle, *mut Program);
    /// The profile for every program that has none of its own.
    base: 0xda84_66a0 (Handle, *mut Handle);
    profile: 0x61cd_6fd6 (Handle, Handle, *mut Profile);
    new_profile: 0xcc17_6068 (Handle, *mut Profile, *mut Handle);
    drop_profile: 0x1709_3206 (Handle, Handle);
    new_program: 0x4347_a9de (Handle, Handle, *mut Program);
    get: 0x73bf_8338 (Handle, Handle, u32, *mut Setting);
    set: 0x577d_d202 (Handle, Handle, *mut Setting);
    unset: 0xe4a2_6362 (Handle, Handle, u32);
    /// To and from a file, for tests.
    #[allow(dead_code)]
    save_to: 0x2be2_5df8 (Handle, *const Text);
    #[allow(dead_code)]
    load_from: 0xd3ed_e889 (Handle, *const Text);
}

fn driver() -> Option<&'static Driver> {
    static IT: OnceLock<Option<Driver>> = OnceLock::new();
    IT.get_or_init(Driver::load).as_ref()
}

const NOT_SET: i32 = -160;
const NO_SUCH_PROGRAM: i32 = -166;

fn wide(s: &str) -> Box<Text> {
    let mut t = Box::new([0; 2048]);
    // The last one stays 0.
    t[..2047].iter_mut().zip(s.encode_utf16()).for_each(|(a, b)| *a = b);
    t
}

fn narrow(t: &[u16]) -> String {
    String::from_utf16_lossy(&t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())])
}

// ---- the screens

/// What the driver says about G-SYNC on a screen, and what the screen can do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Says {
    /// It runs right now.
    pub active: bool,
    pub possible: bool,
    pub asked: bool,
    /// The screen is in the mode for it, on the desktop, too.
    pub mode: bool,
    /// The screen offers variable refresh at all; in its present mode. None:
    /// the driver doesn't say.
    pub offers: Option<(bool, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    /// The name on its case, as Windows knows it.
    pub name: String,
    /// The one the video is on.
    pub here: bool,
    /// None: it isn't on an NVIDIA card.
    pub says: Option<Says>,
}

/// Why G-SYNC can't start on a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hitch {
    /// The screen could, but the driver has it switched off for it.
    Off,
    /// The driver would, but the screen says it has no such range.
    NoRange,
    /// The screen could in another mode (resolution, refresh rate, cable).
    NotInThisMode,
    /// Neither of them can.
    Neither,
}

impl Says {
    fn of(bits: u32, offers: Option<(bool, bool)>) -> Says {
        let bit = |n: u32| bits >> n & 1 == 1;
        Says { active: bit(0), possible: bit(1), asked: bit(2), mode: bit(4), offers }
    }

    pub fn hitch(&self) -> Option<Hitch> {
        let driver = self.possible || self.asked;
        match self.offers {
            _ if self.active => None,
            Some((true, true)) => (!driver).then_some(Hitch::Off),
            Some((true, false)) => Some(Hitch::NotInThisMode),
            Some((false, _)) => Some(if driver { Hitch::NoRange } else { Hitch::Neither }),
            None => None,
        }
    }
}

/// Windows' name for each screen in use (`\\.\DISPLAY1`) and the one on it.
fn names() -> Vec<(String, String)> {
    let mut found = Vec::new();
    // SAFETY: the counts come from Windows, and each request says its own size.
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).0 != 0 {
            return found;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None).0 != 0 {
            return found;
        }
        for p in &path[..paths as usize] {
            let mut from = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32, adapterId: p.sourceInfo.adapterId, id: p.sourceInfo.id },
                ..Default::default()
            };
            let mut to = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32, adapterId: p.targetInfo.adapterId, id: p.targetInfo.id },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut from.header) == 0 {
                let known = DisplayConfigGetDeviceInfo(&mut to.header) == 0;
                let name = narrow(&to.monitorFriendlyDeviceName).trim().to_string();
                found.push((narrow(&from.viewGdiDeviceName), if known && !name.is_empty() { name } else { format!("screen {}", found.len() + 1) }));
            }
        }
    }
    found
}

/// Every screen in use. `video`: the monitor (HMONITOR) the video is on.
pub fn screens(video: isize) -> Vec<Screen> {
    let mut about = MONITORINFOEXW::default();
    about.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: the structure says its size; an old handle only fails.
    let here = unsafe { GetMonitorInfoW(HMONITOR(video as *mut c_void), &mut about.monitorInfo) }.as_bool().then(|| narrow(&about.szDevice));
    names().into_iter().map(|(device, name)| Screen { here: here.as_ref() == Some(&device), says: driver().and_then(|d| ask(d, &device)), name }).collect()
}

fn ask(d: &Driver, device: &str) -> Option<Says> {
    let device = CString::new(device).ok()?;
    let (mut id, mut vrr, mut can) = (0, blank::<VrrInfo>(), blank::<Abilities>());
    (can.size, can.kind) = (size_of::<Abilities>() as u16, 0x1002);
    // SAFETY: a name with its end, and structures that say their size.
    unsafe {
        if (d.screen)(device.as_ptr(), &mut id) != 0 || (d.vrr)(id, &mut *vrr) != 0 {
            return None;
        }
        // Bit 0: the screen has variable refresh; bit 4: in its present mode.
        let offers = ((d.abilities)(id, &mut *can) == 0 && can.valid & 1 == 1).then_some((can.data[0] & 1 == 1, can.data[0] & 0x10 != 0));
        Some(Says::of(vrr.bits, offers))
    }
}

// ---- the setting

/// "Enable G-SYNC globally" and "VRR requested state", as NVIDIA calls them.
/// Every program can have its own; 2 is "full screen and windowed".
const PAIR: [u32; 2] = [0x1194_f158, 0x1094_f1f7];
const WINDOWED: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permit {
    Given,
    Missing,
    /// VRV's program is in a profile together with others.
    Shared,
}

/// Why it couldn't be read or changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// No NVIDIA driver here.
    Driver,
    /// Only an administrator may.
    Admin,
    Shared,
    /// The driver took it, and says something else afterwards.
    Unconfirmed,
    /// The note of how it was before can't be written or read.
    Note(String),
    Code(i32),
}

impl No {
    /// In words for the person at the screen.
    pub fn say(&self) -> String {
        match self {
            No::Driver => "No NVIDIA driver settings found (needs an NVIDIA graphics card and its driver).".into(),
            No::Admin => "Needs administrator rights: start VRV as administrator once (right-click → Run as administrator), click again, then start it normally.".into(),
            No::Shared => "VRV shares a driver profile with other programs, so VRV won’t change it. NVIDIA Profile Inspector can.".into(),
            No::Unconfirmed => "The driver didn’t confirm the change; look in the NVIDIA Control Panel.".into(),
            No::Note(why) => why.clone(),
            No::Code(n) => format!("The NVIDIA driver settings couldn’t be used (its answer: {n})."),
        }
    }
}

fn checked(code: i32) -> Result<(), No> {
    match code {
        0 => Ok(()),
        -137 | -175 => Err(No::Admin),
        n => Err(No::Code(n)),
    }
}

/// How the two settings were for VRV before it changed them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Before {
    /// VRV had a profile of its own.
    profile: bool,
    values: [Option<u32>; 2],
}

impl Before {
    fn write(&self) -> String {
        json!({ "profile": self.profile, "mode": self.values[0], "request": self.values[1] }).to_string()
    }

    /// Also as VRV wrote it until 2026.12.22: `exists`, and for both settings
    /// (in the same order) a `value` and whether it was VRV's own (`local`).
    fn read(note: &[u8]) -> Option<Before> {
        let v: Value = serde_json::from_slice(note).ok()?;
        let number = |v: &Value| v.as_u64().map(|n| n as u32);
        if let Some(profile) = v["profile"].as_bool() {
            return Some(Before { profile, values: [number(&v["mode"]), number(&v["request"])] });
        }
        let old = |n: usize| number(&v["value"][n]).filter(|_| v["local"][n].as_bool() == Some(true));
        Some(Before { profile: v["exists"].as_bool()?, values: [old(0), old(1)] })
    }
}

/// The driver's settings, as they were when it was opened. What's changed in
/// it counts only once it's saved.
struct Session {
    d: &'static Driver,
    it: Handle,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, and closed once.
        unsafe { (self.d.close)(self.it) };
    }
}

// SAFETY (for all of them): the session is open, handles of profiles come from
// it, and structures say their size.
impl Session {
    fn empty() -> Result<Session, No> {
        let d = driver().ok_or(No::Driver)?;
        let mut it = std::ptr::null_mut();
        checked(unsafe { (d.open)(&mut it) })?;
        Ok(Session { d, it })
    }

    fn open() -> Result<Session, No> {
        let s = Session::empty()?;
        checked(unsafe { (s.d.load)(s.it) })?;
        Ok(s)
    }

    fn save(&self) -> Result<(), No> {
        checked(unsafe { (self.d.save)(self.it) })
    }

    /// The profile the driver uses for a program.
    fn find(&self, program: &str) -> Result<Option<Handle>, No> {
        let (mut p, mut a) = (std::ptr::null_mut(), blank::<Program>());
        match unsafe { (self.d.find)(self.it, &*wide(program), &mut p, &mut *a) } {
            NO_SUCH_PROGRAM => Ok(None),
            n => checked(n).map(|()| Some(p)),
        }
    }

    fn about(&self, p: Handle) -> Result<Box<Profile>, No> {
        let mut i = blank::<Profile>();
        checked(unsafe { (self.d.profile)(self.it, p, &mut *i) }).map(|()| i)
    }

    /// Others use it, too, or it came with the driver.
    fn shared(&self, p: Handle) -> Result<bool, No> {
        self.about(p).map(|i| i.programs != 1 || i.predefined != 0)
    }

    /// A setting as the profile gives it, and whether it's the profile's own;
    /// None: nobody has set it.
    fn setting(&self, p: Handle, id: u32) -> Result<Option<(u32, bool)>, No> {
        let mut s = blank::<Setting>();
        match unsafe { (self.d.get)(self.it, p, id, &mut *s) } {
            NOT_SET => Ok(None),
            n => checked(n).map(|()| Some((s.now.number, s.place == 0))),
        }
    }

    /// What the profile itself says; None: it leaves that to the global one.
    fn number(&self, p: Handle, id: u32) -> Result<Option<u32>, No> {
        Ok(self.setting(p, id)?.filter(|s| s.1).map(|s| s.0))
    }

    fn numbers(&self, p: Handle) -> Result<[Option<u32>; 2], No> {
        Ok([self.number(p, PAIR[0])?, self.number(p, PAIR[1])?])
    }

    /// Sets it, or takes it out. True: that was a change.
    fn put(&self, p: Handle, id: u32, to: Option<u32>) -> Result<bool, No> {
        let is = self.number(p, id)?;
        if is == to {
            return Ok(false);
        }
        let Some(number) = to else {
            return checked(unsafe { (self.d.unset)(self.it, p, id) }).map(|()| true);
        };
        let mut s = blank::<Setting>();
        (s.id, s.now.number) = (id, number);
        checked(unsafe { (self.d.set)(self.it, p, &mut *s) }).map(|()| true)
    }

    /// A profile for one program alone.
    fn add(&self, program: &str) -> Result<Handle, No> {
        let (mut i, mut p) = (blank::<Profile>(), std::ptr::null_mut());
        i.name = *wide(&format!("VRV (REBORN MP) - {program}"));
        checked(unsafe { (self.d.new_profile)(self.it, &mut *i, &mut p) })?;
        let mut a = blank::<Program>();
        (a.name, a.friendly) = (*wide(program), *wide("VRV (REBORN MP)"));
        checked(unsafe { (self.d.new_program)(self.it, p, &mut *a) }).map(|()| p)
    }

    fn permit(&self, program: &str) -> Result<Permit, No> {
        let own = self.find(program)?;
        let p = match own {
            Some(p) => p,
            None => {
                let mut base = std::ptr::null_mut();
                checked(unsafe { (self.d.base)(self.it, &mut base) })?;
                base
            }
        };
        let mut given = true;
        for id in PAIR {
            given &= self.setting(p, id)?.is_some_and(|s| s.0 == WINDOWED);
        }
        Ok(match own {
            _ if given => Permit::Given,
            Some(p) if self.shared(p)? => Permit::Shared,
            _ => Permit::Missing,
        })
    }

    fn before(&self, program: &str) -> Result<Before, No> {
        Ok(match self.find(program)? {
            Some(p) => Before { profile: true, values: self.numbers(p)? },
            None => Before::default(),
        })
    }

    fn allow(&self, program: &str) -> Result<bool, No> {
        let p = match self.find(program)? {
            Some(p) if self.shared(p)? => return Err(No::Shared),
            Some(p) => p,
            None => self.add(program)?,
        };
        Ok(self.put(p, PAIR[0], Some(WINDOWED))? | self.put(p, PAIR[1], Some(WINDOWED))?)
    }

    fn put_back(&self, program: &str, b: &Before) -> Result<bool, No> {
        let Some(p) = self.find(program)? else { return Ok(false) };
        if self.shared(p)? {
            return Err(No::Shared);
        }
        let changed = self.put(p, PAIR[0], b.values[0])? | self.put(p, PAIR[1], b.values[1])?;
        // The profile was made for this, and nothing else was put in it.
        if !b.profile && self.about(p)?.settings == 0 {
            checked(unsafe { (self.d.drop_profile)(self.it, p) })?;
            return Ok(true);
        }
        Ok(changed)
    }
}

/// VRV's program, as NVIDIA writes paths.
fn vrv() -> Result<String, No> {
    std::env::current_exe().map(|p| p.to_string_lossy().replace('\\', "/")).map_err(|e| No::Note(e.to_string()))
}

/// Whether this VRV may use G-SYNC in a window.
pub fn permit() -> Result<Permit, No> {
    Session::open()?.permit(&vrv()?)
}

/// Lets it. How it was before is written to `note` first. True: the driver's
/// settings were changed.
pub fn allow(note: &Path) -> Result<bool, No> {
    let (s, vrv) = (Session::open()?, vrv()?);
    if s.permit(&vrv)? == Permit::Given {
        return Ok(false);
    }
    if !note.is_file() {
        let before = s.before(&vrv)?.write();
        let kept = note.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(note, before));
        kept.map_err(|e| No::Note(format!("How it was couldn’t be written down ({e}), so nothing was changed.")))?;
    }
    s.allow(&vrv)?;
    s.save()?;
    if permit()? == Permit::Given { Ok(true) } else { Err(No::Unconfirmed) }
}

/// Puts it back to how `note` says it was, and removes the note.
pub fn restore(note: &Path) -> Result<bool, No> {
    let before = std::fs::read(note).ok().and_then(|n| Before::read(&n)).ok_or_else(|| No::Note("The note of how it was couldn’t be read.".into()))?;
    let (s, vrv) = (Session::open()?, vrv()?);
    let changed = s.put_back(&vrv, &before)?;
    if changed {
        s.save()?;
        let now = Session::open()?.before(&vrv)?;
        if now.values != before.values {
            return Err(No::Unconfirmed);
        }
    }
    let _ = std::fs::remove_file(note);
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_have_nvidias_sizes() {
        assert_eq!((size_of::<VrrInfo>(), size_of::<Abilities>(), size_of::<Program>(), size_of::<Profile>(), size_of::<Setting>()), (24, 68, 12_296, 4_116, 12_320));
        assert_eq!((blank::<Setting>().version, blank::<VrrInfo>().version), (0x1_3020, 0x1_0018));
    }

    /// The cases met on real screens in November 2026.
    #[test]
    fn why_it_cannot_start() {
        let h = |bits, offers| Says::of(bits, offers).hitch();
        // Two screens were unplugged and back: G-SYNC was on for the other one.
        assert_eq!(h(0b0_0000, Some((true, true))), Some(Hitch::Off));
        // A screen under a changed EDID without the range.
        assert_eq!(h(0b0_0010, Some((false, false))), Some(Hitch::NoRange));
        assert_eq!(h(0b0_0010, Some((true, false))), Some(Hitch::NotInThisMode));
        // An ordinary 60 Hz television.
        assert_eq!(h(0, Some((false, false))), Some(Hitch::Neither));
        // Asked for, possible, or running: nothing is wrong.
        assert_eq!([h(0b1_0010, Some((true, true))), h(0b0_0100, Some((true, true))), h(0b0_0001, Some((false, false))), h(0, None)], [None; 4]);
    }

    #[test]
    fn notes_old_and_new() {
        let b = Before { profile: true, values: [None, Some(1)] };
        assert_eq!(Before::read(b.write().as_bytes()), Some(b));
        // As VRV 2026.11 to 2026.12.22 wrote it.
        let old = br#"{"executable":"c:\\vrv\\vrv-reborn.exe","profile_name":"","exists":false,"isolated":true,"configured":false,"setting_count":0,"value":[1,1],"local":[false,false],"global_value":[1,1],"global_local":[true,true],"error":"None","driver_status":0,"changed":false}"#;
        assert_eq!(Before::read(old), Some(Before::default()));
        let old = br#"{"exists":true,"value":[2,0],"local":[true,false]}"#;
        assert_eq!(Before::read(old), Some(Before { profile: true, values: [Some(2), None] }));
        assert_eq!((Before::read(b"{}"), Before::read(b"no")), (None, None));
    }

    /// With the driver's own functions, and never saved to it: what's changed
    /// lives in the session, and in a file of this test's.
    #[test]
    fn allowed_and_put_back() {
        let Ok(s) = Session::open() else { return println!("no NVIDIA driver here") };
        let me = format!("c:/nowhere at all {}/vrv-reborn.exe", std::process::id());
        // What holds for every program here: allowed or not.
        let usual = s.permit(&me).unwrap();
        assert!(usual != Permit::Shared && s.before(&me) == Ok(Before::default()));
        assert_eq!((s.allow(&me), s.permit(&me), s.allow(&me)), (Ok(true), Ok(Permit::Given), Ok(false)));
        // Another session doesn't know of it: nothing was saved.
        assert_eq!(Session::open().unwrap().before(&me), Ok(Before::default()));
        // By way of a file, it's all there.
        let file = std::env::temp_dir().join(format!("vrv-gsync-{}.nvidia", std::process::id()));
        let name = wide(&file.to_string_lossy());
        assert_eq!(unsafe { (s.d.save_to)(s.it, &*name) }, 0);
        let other = Session::empty().unwrap();
        assert_eq!((unsafe { (other.d.load_from)(other.it, &*name) }, other.permit(&me)), (0, Ok(Permit::Given)));
        std::fs::remove_file(&file).unwrap();
        // Back to nothing: the profile goes, too.
        assert_eq!((s.put_back(&me, &Before::default()), s.before(&me), s.put_back(&me, &Before::default())), (Ok(true), Ok(Before::default()), Ok(false)));
        assert_eq!(s.permit(&me), Ok(usual));
        // A profile that was there with a setting of its own keeps it.
        let p = s.add(&me).unwrap();
        s.put(p, PAIR[1], Some(1)).unwrap();
        let before = s.before(&me).unwrap();
        assert_eq!((&before, s.permit(&me)), (&Before { profile: true, values: [None, Some(1)] }, Ok(Permit::Missing)));
        s.allow(&me).unwrap();
        assert_eq!((s.put_back(&me, &before), s.before(&me)), (Ok(true), Ok(before)));
        // One that's shared is left alone.
        let mut a = blank::<Program>();
        a.name = *wide("c:/nowhere at all/other.exe");
        assert_eq!(unsafe { (s.d.new_program)(s.it, p, &mut *a) }, 0);
        assert_eq!((s.permit(&me), s.allow(&me), s.put_back(&me, &Before::default())), (Ok(Permit::Shared), Err(No::Shared), Err(No::Shared)));
    }

    /// Prints what this PC has; it only reads.
    #[test]
    #[ignore = "prints what this PC has"]
    fn gsync_here() {
        let t = std::time::Instant::now();
        for s in screens(0) {
            println!("{s:?} {:?}", s.says.and_then(|s| s.hitch()));
        }
        println!("{:.0} ms; this program: {:?}", t.elapsed().as_secs_f64() * 1e3, permit());
        let installed = format!("{}/Programs/VRV REBORN MP/vrv-reborn.exe", std::env::var("LOCALAPPDATA").unwrap_or_default());
        println!("the installed VRV: {:?}", Session::open().and_then(|s| s.permit(&installed)));
    }
}
