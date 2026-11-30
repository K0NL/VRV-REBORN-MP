//! The monitor the window is on: resolution and whether Windows HDR is on
//! for it (DXGI output colour space). Shown in the status bar, so it follows
//! the window when it moves to another screen.
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::core::Interface;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub monitor: isize,
    pub width: u32,
    pub height: u32,
    /// Windows HDR is on for this monitor (HDR10 / PQ output colour space).
    pub hdr: bool,
}

pub fn query(hwnd: HWND) -> Option<Screen> {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut info).as_bool() {
            return None;
        }
        let r = info.rcMonitor;
        let mut screen = Screen {
            monitor: mon.0 as isize,
            width: (r.right - r.left).max(0) as u32,
            height: (r.bottom - r.top).max(0) as u32,
            hdr: false,
        };
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            'adapters: for a in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(a) else { break };
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let Ok(desc) = output.GetDesc() else { continue };
                    if desc.Monitor != mon {
                        continue;
                    }
                    if let Ok(o6) = output.cast::<IDXGIOutput6>() {
                        if let Ok(d1) = o6.GetDesc1() {
                            screen.hdr = d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                            // DXGI reports the desktop size in physical pixels too.
                            let c = d1.DesktopCoordinates;
                            screen.width = (c.right - c.left).max(0) as u32;
                            screen.height = (c.bottom - c.top).max(0) as u32;
                        }
                    }
                    break 'adapters;
                }
            }
        }
        Some(screen)
    }
}

/// The user's Pictures folder (follows OneDrive / moved folders).
pub fn pictures_dir() -> std::path::PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return std::path::PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default().join("Pictures")
}

/// The user's Downloads folder (where browsers save NVIDIA's SDK zip).
pub fn downloads_dir() -> std::path::PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return std::path::PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default().join("Downloads")
}

/// The user's Videos folder (Windows' known folder; it can live elsewhere).
pub fn videos_dir() -> std::path::PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return std::path::PathBuf::from(s);
            }
        }
    }
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_default().join("Videos")
}

/// The graphics card's name and whether it is NVIDIA's: the first NVIDIA
/// adapter, else the first hardware one (DXGI; software adapters skipped).
pub fn gpu_name() -> Option<(String, bool)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut first = None;
        for i in 0..16 {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & 2 != 0 {
                continue; // DXGI_ADAPTER_FLAG_SOFTWARE (Microsoft Basic Render Driver)
            }
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len]).trim().to_string();
            if desc.VendorId == 0x10DE {
                return Some((name, true));
            }
            first.get_or_insert(name);
        }
        first.map(|n| (n, false))
    }
}

/// Opens a web page in the default browser.
pub fn open_url(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};
    let wide: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}
