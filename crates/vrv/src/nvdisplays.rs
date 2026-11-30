//! The NVIDIA driver's G-SYNC state of every screen, with each screen's name
//! from its EDID (e.g. "Main Monitor"). Read-only NVAPI: the calls Veyra makes for
//! the video's screen (NvidiaVrr.h), plus the GPU's display list. Used to say
//! where G-SYNC is on when the video's screen has it off in the driver.

use std::ffi::c_void;
use std::sync::OnceLock;

use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFOEXW};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvScreen {
    /// The monitor's name from its EDID, else its model code ("VRV1234").
    pub name: String,
    /// The driver has G-SYNC available on it (GetVRRInfo bIsVRRPossible).
    pub possible: bool,
    /// The screen the video is on.
    pub here: bool,
}

#[repr(C)]
#[derive(Default)]
struct VrrInfo {
    version: u32,
    flags: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DisplayIds {
    version: u32,
    connector: u32,
    display_id: u32,
    bits: u32,
}

#[repr(C)]
struct Edid {
    version: u32,
    data: [u8; 256],
    size: u32,
    edid_id: u32,
    offset: u32,
}

struct Api {
    id_by_name: unsafe extern "C" fn(*const u8, *mut u32) -> i32,
    get_vrr: unsafe extern "C" fn(u32, *mut VrrInfo) -> i32,
    enum_gpus: unsafe extern "C" fn(*mut *mut c_void, *mut u32) -> i32,
    connected: unsafe extern "C" fn(*mut c_void, *mut DisplayIds, *mut u32, u32) -> i32,
    get_edid: unsafe extern "C" fn(*mut c_void, u32, *mut Edid) -> i32,
}

/// NVAPI from System32 only (as Veyra loads it), initialised once.
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let name: Vec<u16> = "nvapi64.dll".encode_utf16().chain(Some(0)).collect();
        let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if module.is_null() {
            return None;
        }
        let query: unsafe extern "C" fn(u32) -> *mut c_void = std::mem::transmute(GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast())?);
        let f = |id: u32| {
            let p = query(id);
            (!p.is_null()).then_some(p)
        };
        let init: unsafe extern "C" fn() -> i32 = std::mem::transmute(f(0x0150E828)?);
        if init() != 0 {
            return None;
        }
        Some(Api {
            id_by_name: std::mem::transmute(f(0xAE457190)?),
            get_vrr: std::mem::transmute(f(0xDF8FDA57)?),
            enum_gpus: std::mem::transmute(f(0xE5AC921F)?),
            connected: std::mem::transmute(f(0x0078DBA2)?),
            get_edid: std::mem::transmute(f(0x37D32E69)?),
        })
    })
    .as_ref()
}

/// The EDID's monitor name (descriptor 0xFC), else its model code.
pub fn edid_name(e: &[u8]) -> Option<String> {
    if e.len() < 128 || e[0..8] != [0, 255, 255, 255, 255, 255, 255, 0] {
        return None;
    }
    for k in 0..4 {
        let d = &e[54 + k * 18..54 + (k + 1) * 18];
        if d[0] == 0 && d[1] == 0 && d[3] == 0xFC {
            let name: String = d[5..18].iter().take_while(|c| **c != 0x0A).map(|c| *c as char).collect();
            let name = name.trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    let m = u16::from_be_bytes([e[8], e[9]]);
    let letters: String = [(m >> 10) & 31, (m >> 5) & 31, m & 31].iter().map(|c| (b'A' + (*c as u8).saturating_sub(1)) as char).collect();
    Some(format!("{letters}{:04X}", u16::from_le_bytes([e[10], e[11]])))
}

/// Every screen on the NVIDIA GPUs with its G-SYNC state. `monitor` is the
/// HMONITOR the video is on (marks `here`). NVAPI can stall: call this off
/// the UI thread.
pub fn screens(monitor: isize) -> Result<Vec<NvScreen>, String> {
    let api = api().ok_or("the NVIDIA driver interface isn't available")?;
    unsafe {
        // The video's screen: its Windows name, then the driver's display id.
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let mut here = None;
        if GetMonitorInfoW(monitor as _, &mut info.monitorInfo) != 0 {
            let n = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..n]);
            let mut id = 0u32;
            if (api.id_by_name)(format!("{name}\0").as_ptr(), &mut id) == 0 {
                here = Some(id);
            }
        }
        let mut gpus = [std::ptr::null_mut::<c_void>(); 64];
        let mut count = 0u32;
        if (api.enum_gpus)(gpus.as_mut_ptr(), &mut count) != 0 {
            return Err("the NVIDIA driver didn't list its graphics cards".into());
        }
        let mut out = Vec::new();
        for g in gpus.iter().take(count as usize) {
            let mut n = 0u32;
            if (api.connected)(*g, std::ptr::null_mut(), &mut n, 0) != 0 || n == 0 {
                continue;
            }
            // NV_GPU_DISPLAYIDS version 3, else 1 (both 16 bytes).
            for version in [16 | (3 << 16), 16 | (1 << 16)] {
                let mut ids = vec![DisplayIds { version, ..Default::default() }; n as usize];
                let mut m = n;
                if (api.connected)(*g, ids.as_mut_ptr(), &mut m, 0) != 0 {
                    continue;
                }
                for d in ids.iter().take(m as usize) {
                    let active = d.bits >> 2 & 1 == 1;
                    if !active {
                        continue;
                    }
                    let mut e = Edid { version: 272 | (3 << 16), data: [0; 256], size: 0, edid_id: 0, offset: 0 };
                    let name = if (api.get_edid)(*g, d.display_id, &mut e) == 0 { edid_name(&e.data) } else { None };
                    let mut v = VrrInfo { version: 24 | (1 << 16), ..Default::default() };
                    let possible = (api.get_vrr)(d.display_id, &mut v) == 0 && v.flags & 2 != 0;
                    out.push(NvScreen {
                        name: name.unwrap_or_else(|| format!("display {:#x}", d.display_id)),
                        possible,
                        here: here == Some(d.display_id),
                    });
                }
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edid(name: Option<&str>) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[0..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        // "VRV": V=22, R=18, V=22
        let m: u16 = (22 << 10) | (18 << 5) | 22;
        e[8..10].copy_from_slice(&m.to_be_bytes());
        e[10..12].copy_from_slice(&0x1234u16.to_le_bytes());
        if let Some(n) = name {
            let d = &mut e[72..90];
            d[3] = 0xFC;
            for (i, b) in n.bytes().take(13).enumerate() {
                d[5 + i] = b;
            }
            if n.len() < 13 {
                d[5 + n.len()] = 0x0A;
            }
        }
        e
    }

    #[test]
    fn names_from_edid() {
        assert_eq!(edid_name(&edid(Some("Main Monitor"))).as_deref(), Some("Main Monitor"));
        assert_eq!(edid_name(&edid(None)).as_deref(), Some("VRV1234"));
        assert_eq!(edid_name(&[0u8; 128]), None);
    }

    /// Read-only: prints what the driver says about each screen on this PC.
    /// Run: cargo test -p vrv nvdisplays_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn nvdisplays_live() {
        use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
        let primary = unsafe { MonitorFromPoint(windows_sys::Win32::Foundation::POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        for s in screens(primary as isize).unwrap() {
            println!("{s:?}");
        }
    }
}
