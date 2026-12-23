//! Videos opened from outside VRV: File Explorer ("Open with", or a double
//! click once VRV is your player for a type), the command line, and files
//! dragged onto VRV's windows.
//!
//! One VRV per data folder. Explorer starts VRV once per file, so a second
//! start hands its files to the VRV already open, which plays them and
//! comes to the front, and the second one ends. A named mutex tells whether
//! a VRV runs; a hidden message-only window takes the files (WM_COPYDATA).
//!
//! Everything arrives in one queue that the app reads on the UI thread once
//! it has started (app.rs shell_requests).
use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, RegisterClassW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COPYDATA, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::app::tlog;

/// Where files came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Named after the program when this VRV started (Explorer does this).
    CommandLine,
    /// Handed over by a second VRV that then ended.
    OtherVrv,
    /// Dropped on one of VRV's windows.
    Drop,
}

pub struct Request {
    pub files: Vec<PathBuf>,
    pub via: Via,
}

static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());

/// This VRV is closing: a second VRV waits for it to end instead.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// The requests waiting, oldest first.
pub fn take() -> Vec<Request> {
    QUEUE.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
}

/// Something waits to be opened.
pub fn pending() -> bool {
    QUEUE.lock().is_ok_and(|q| !q.is_empty())
}

pub fn closing() {
    CLOSING.store(true, Ordering::Relaxed);
}

fn push(r: Request) {
    if let Ok(mut q) = QUEUE.lock() {
        match q.back_mut() {
            // winit reports a drop one file at a time: keep its files together.
            Some(last) if r.via == Via::Drop && last.via == Via::Drop => last.files.extend(r.files),
            _ => q.push_back(r),
        }
    }
    // Read on the UI thread, never inside a window procedure. Before the
    // event loop runs this fails, and startup reads the queue itself.
    let _ = slint::invoke_from_event_loop(crate::app::on_shell_request);
}

// ------------------------------------------------------------------ kinds

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Subtitle,
    Other,
}

/// Subtitle files VRV loads onto the video playing: the Load subtitle file
/// dialog's types, without .txt (a text file dropped is rarely subtitles).
const SUBTITLE_EXT: [&str; 8] = ["srt", "ass", "ssa", "vtt", "sup", "idx", "sub", "smi"];

pub fn kind(p: &Path) -> Kind {
    let Some(ext) = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else { return Kind::Other };
    if crate::library::VIDEO_EXT.contains(&ext.as_str()) {
        Kind::Video
    } else if SUBTITLE_EXT.contains(&ext.as_str()) {
        Kind::Subtitle
    } else {
        Kind::Other
    }
}

// ---------------------------------------------------------- command line

/// The files named after the program. Explorer passes one, quoted. Flags
/// (`-x`, `--x`) are left out; a relative name is from the current folder.
pub fn files_from_args() -> Vec<PathBuf> {
    files_from(std::env::args_os().skip(1))
}

fn files_from(args: impl IntoIterator<Item = OsString>) -> Vec<PathBuf> {
    args.into_iter()
        .filter(|a| !a.is_empty() && !a.to_string_lossy().starts_with('-'))
        .map(|a| {
            let p = PathBuf::from(a);
            std::path::absolute(&p).unwrap_or(p)
        })
        .collect()
}

// ------------------------------------------------------- one VRV at a time

/// Held for as long as this VRV runs (the mutex other VRVs wait on).
pub struct Instance {
    _mutex: windows_sys::Win32::Foundation::HANDLE,
}

/// Names a VRV by its data folder, so a test copy (VRV_DATA_DIR) and your
/// own VRV never meet. FNV-1a: the same value from every build.
pub fn instance_key(data_dir: &Path) -> String {
    let abs = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut s = abs.to_string_lossy().replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn listener_title(key: &str) -> Vec<u16> {
    format!("VRV-REBORN-MP-{key}").encode_utf16().chain([0]).collect()
}

/// Starts this VRV, or hands `files` to the VRV already open with this
/// data folder and returns None: this one then ends.
pub fn claim(data_dir: &Path, files: Vec<PathBuf>) -> Option<Instance> {
    claim_within(data_dir, files, Duration::from_secs(15))
}

fn claim_within(data_dir: &Path, files: Vec<PathBuf>, limit: Duration) -> Option<Instance> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let key = instance_key(data_dir);
    let name: Vec<u16> = format!("Local\\VRV-REBORN-MP-{key}").encode_utf16().chain([0]).collect();
    // Owned by this thread (the UI thread) until the process ends.
    let (mutex, existed) = unsafe {
        SetLastError(0);
        let m = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        (m, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if !mutex.is_null() && existed {
        match hand_over(&key, mutex, &files, limit) {
            Waited::HandedOver => {
                tlog(&format!("handoff: gave {} file(s) to the VRV already open", files.len()));
                unsafe { CloseHandle(mutex) };
                return None;
            }
            Waited::Owner => tlog("handoff: the VRV that was open has closed; this one starts"),
            // Not answering: start anyway, as VRV did before there was a handoff.
            Waited::TimedOut => tlog("handoff: the VRV already open isn't answering; this one starts too"),
        }
    }
    listen(&key);
    if !files.is_empty() {
        tlog(&format!("open: {} file(s) on the command line", files.len()));
        push(Request { files, via: Via::CommandLine });
    }
    Some(Instance { _mutex: mutex })
}

enum Waited {
    HandedOver,
    /// The other VRV ended and this one owns the mutex now.
    Owner,
    TimedOut,
}

fn hand_over(key: &str, mutex: windows_sys::Win32::Foundation::HANDLE, files: &[PathBuf], limit: Duration) -> Waited {
    use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let until = Instant::now() + limit;
    loop {
        if send(key, files) {
            return Waited::HandedOver;
        }
        // Not listening yet (starting) or any more (closing): wait for it to
        // end. Its mutex is let go (abandoned) when its process ends.
        let w = unsafe { WaitForSingleObject(mutex, 250) };
        if w == WAIT_OBJECT_0 || w == WAIT_ABANDONED {
            return Waited::Owner;
        }
        if Instant::now() >= until {
            return Waited::TimedOut;
        }
    }
}

/// WM_COPYDATA from another VRV ("VRV1").
const MAGIC: usize = 0x5652_5631;
/// Plenty for the paths Explorer passes (one at a time).
const MAX_BYTES: u32 = 256 * 1024;
const CLASS: PCWSTR = w!("VrvRebornHandoff");

/// Paths as UTF-16, each ended by a NUL.
fn encode(files: &[PathBuf]) -> Vec<u16> {
    files.iter().flat_map(|f| f.as_os_str().encode_wide().chain([0])).collect()
}

fn decode(bytes: &[u8]) -> Vec<PathBuf> {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    units.split(|u| *u == 0).filter(|s| !s.is_empty()).map(|s| PathBuf::from(OsString::from_wide(s))).collect()
}

/// Hands `files` to the VRV listening as `key` (none: it just comes to the
/// front). True when it took them.
fn send(key: &str, files: &[PathBuf]) -> bool {
    let title = listener_title(key);
    let Ok(to) = (unsafe { FindWindowExW(Some(HWND_MESSAGE), None, CLASS, PCWSTR(title.as_ptr())) }) else { return false };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(to, Some(&mut pid as *mut u32)) };
    // Explorer started this process, so it may bring a window to the front;
    // passing that on lets the open VRV bring itself forward.
    let _ = unsafe { AllowSetForegroundWindow(pid) };
    let mut data = encode(files);
    let cds = COPYDATASTRUCT {
        dwData: MAGIC,
        cbData: (data.len() * 2) as u32,
        lpData: if data.is_empty() { std::ptr::null_mut() } else { data.as_mut_ptr().cast() },
    };
    let mut result = 0usize;
    let sent = unsafe { SendMessageTimeoutW(to, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const COPYDATASTRUCT as isize), SMTO_ABORTIFHUNG, 5000, Some(&mut result as *mut usize)) };
    sent.0 != 0 && result == 1
}

/// The hidden window a second VRV finds (by class and title, among
/// message-only windows) and hands its files to.
fn listen(key: &str) {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSW { lpfnWndProc: Some(listener_proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&wc);
        let title = listener_title(key);
        if let Err(e) = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, PCWSTR(title.as_ptr()), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None) {
            tlog(&format!("handoff: no listener window ({e})"));
        }
    }
}

unsafe extern "system" fn listener_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_COPYDATA {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    // Closing: the other VRV waits for this one to end and opens them itself.
    if CLOSING.load(Ordering::Relaxed) || lp.0 == 0 {
        return LRESULT(0);
    }
    let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
    if cds.dwData != MAGIC || cds.cbData % 2 != 0 || cds.cbData > MAX_BYTES || (cds.cbData > 0 && cds.lpData.is_null()) {
        return LRESULT(0);
    }
    let bytes = if cds.cbData == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) } };
    let files = decode(bytes);
    tlog(&format!("handoff: received {} file(s)", files.len()));
    push(Request { files, via: Via::OtherVrv });
    LRESULT(1)
}

// ----------------------------------------------------------------- drops

/// Lets `window` take files dragged onto it: winit's drop target reports
/// each file as a DroppedFile event. Slint keeps one winit event filter per
/// window, and this is it: anything else that needs one goes in here too.
pub fn accept_drops(window: &slint::Window) {
    use slint::winit_030::winit::event::WindowEvent;
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    window.on_winit_window_event(|_, e| {
        if let WindowEvent::DroppedFile(p) = e {
            dropped(vec![p.clone()]);
        }
        EventResult::Propagate
    });
}

/// Files dropped on one of VRV's windows.
pub fn dropped(files: Vec<PathBuf>) {
    if !files.is_empty() {
        push(Request { files, via: Via::Drop });
    }
}

/// The files of a WM_DROPFILES drop (the video window takes drops this
/// way), and lets the drop go.
///
/// # Safety
/// `drop` is the HDROP of a WM_DROPFILES message being handled.
pub unsafe fn hdrop_files(drop: HDROP) -> Vec<PathBuf> {
    let n = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut out = Vec::new();
    for i in 0..n {
        let len = unsafe { DragQueryFileW(drop, i, None) } as usize;
        let mut buf = vec![0u16; len + 1];
        let got = unsafe { DragQueryFileW(drop, i, Some(&mut buf)) } as usize;
        if got > 0 {
            out.push(PathBuf::from(OsString::from_wide(&buf[..got.min(len)])));
        }
    }
    unsafe { DragFinish(drop) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, WM_QUIT};

    /// The queue is one per process: tests that use it take turns.
    static QUEUE_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn kinds() {
        assert_eq!(kind(Path::new(r"D:\a\Ep 01.MKV")), Kind::Video);
        assert_eq!(kind(Path::new("x.m2ts")), Kind::Video);
        assert_eq!(kind(Path::new("x.Srt")), Kind::Subtitle);
        assert_eq!(kind(Path::new("x.ass")), Kind::Subtitle);
        assert_eq!(kind(Path::new("notes.txt")), Kind::Other);
        assert_eq!(kind(Path::new(r"D:\a\Season 1")), Kind::Other);
    }

    #[test]
    fn args_keep_files_only() {
        let cwd = std::env::current_dir().unwrap();
        let got = files_from([r"--flag", "", "-x", "rel.mkv", r"D:\a b\ep 1.mkv"].map(OsString::from));
        assert_eq!(got, vec![cwd.join("rel.mkv"), PathBuf::from(r"D:\a b\ep 1.mkv")]);
    }

    #[test]
    fn key_follows_the_folder_not_its_spelling() {
        let a = instance_key(Path::new(r"C:\Users\A\AppData\Roaming\VRV-REBORN"));
        assert_eq!(a, instance_key(Path::new("c:/users/a/appdata/roaming/vrv-reborn/")));
        assert_ne!(a, instance_key(Path::new(r"C:\Temp\vrv-test-data")));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn payload_round_trip() {
        let files = vec![PathBuf::from(r"D:\anime\夜ふかしのうた\S01E01 - 夜ふかし.mkv"), PathBuf::from(r"\\nas\tv\a b.mp4")];
        let units = encode(&files);
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode(&bytes), files);
        assert!(decode(&[]).is_empty());
    }

    /// A unique data folder name per test run (so a unique key).
    fn test_folder(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("vrv-shell-test-{tag}-{}-{nanos}", std::process::id()))
    }

    /// Runs `listen` on a thread of its own with a message loop, like the UI
    /// thread; returns its thread id to stop it with WM_QUIT.
    fn listener_thread(key: String) -> (u32, std::thread::JoinHandle<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            listen(&key);
            tx.send(unsafe { GetCurrentThreadId() }).unwrap();
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                unsafe { DispatchMessageW(&msg) };
            }
        });
        (rx.recv().unwrap(), t)
    }

    fn stop(thread: (u32, std::thread::JoinHandle<()>)) {
        unsafe { PostThreadMessageW(thread.0, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        thread.1.join().unwrap();
    }

    #[test]
    fn handoff_reaches_the_listener_and_closing_refuses() {
        let _turn = QUEUE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let key = instance_key(&test_folder("send"));
        let thread = listener_thread(key.clone());
        let files = vec![PathBuf::from(r"D:\anime\Show\S01E02 - Title.mkv")];
        assert!(send(&key, &files), "the listener takes the files");
        let got: Vec<Request> = take();
        assert!(got.iter().any(|r| r.via == Via::OtherVrv && r.files == files));
        assert!(send(&key, &[]), "nothing to open: just to the front");
        assert!(take().iter().any(|r| r.via == Via::OtherVrv && r.files.is_empty()));
        CLOSING.store(true, Ordering::Relaxed);
        let refused = !send(&key, &files);
        CLOSING.store(false, Ordering::Relaxed);
        assert!(refused, "a closing VRV refuses, so the new one waits for it");
        assert!(!send("0000000000000000", &files), "no VRV with that key");
        stop(thread);
    }

    #[test]
    fn second_start_hands_over_and_ends() {
        let _turn = QUEUE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let folder = test_folder("claim");
        // The first VRV: owns the mutex and listens (on its own thread, as
        // the mutex belongs to the thread that made it).
        let (tx, rx) = std::sync::mpsc::channel();
        let f1 = folder.clone();
        let first = std::thread::spawn(move || {
            let instance = claim_within(&f1, Vec::new(), Duration::from_secs(5));
            tx.send((instance.is_some(), unsafe { GetCurrentThreadId() })).unwrap();
            let mut msg = MSG::default();
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                unsafe { DispatchMessageW(&msg) };
            }
        });
        let (started, first_thread) = rx.recv().unwrap();
        assert!(started);
        // The second: hands its file over and gets no instance.
        let files = vec![PathBuf::from(r"E:\video\b.mp4")];
        let second = std::thread::spawn({
            let (folder, files) = (folder.clone(), files.clone());
            move || claim_within(&folder, files, Duration::from_secs(5)).is_some()
        });
        assert!(!second.join().unwrap(), "the second start ends");
        assert!(take().iter().any(|r| r.via == Via::OtherVrv && r.files == files));
        stop((first_thread, first));
        // The first has ended (its thread, which owned the mutex, is gone):
        // a new start is the VRV now and keeps its file for itself.
        let third = std::thread::spawn({
            let (folder, files) = (folder.clone(), files.clone());
            move || claim_within(&folder, files, Duration::from_secs(5)).is_some()
        });
        assert!(third.join().unwrap(), "with no VRV open, a start runs");
        assert!(take().iter().any(|r| r.via == Via::CommandLine && r.files == files));
    }

    #[test]
    fn drops_of_one_gesture_stay_together() {
        let _turn = QUEUE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let _ = take();
        dropped(vec![PathBuf::from("a.mkv")]);
        dropped(vec![PathBuf::from("a.ass")]);
        let got = take();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].files, vec![PathBuf::from("a.mkv"), PathBuf::from("a.ass")]);
    }

    /// The installer registers VRV for the types it plays, and takes back what
    /// older versions registered beyond them.
    #[test]
    fn installer_lists_the_video_types() {
        let iss = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\packaging\vrv.iss")).unwrap();
        let list = |name: &str| {
            let line = iss.lines().find(|l| l.starts_with(&format!("#dim {name}["))).unwrap_or_else(|| panic!("#dim {name} in vrv.iss"));
            let listed: Vec<String> = line.split('"').skip(1).step_by(2).map(String::from).collect();
            let size: usize = line.split(['[', ']']).nth(1).unwrap().parse().unwrap();
            assert_eq!(size, listed.len(), "the array's size matches its list");
            listed
        };
        let (plays, gone) = (list("VideoTypes"), list("FormerTypes"));
        assert_eq!(plays, crate::library::PLAYS);
        let mut all: Vec<String> = plays.into_iter().chain(gone).collect();
        let mut video: Vec<String> = crate::library::VIDEO_EXT.iter().map(|x| x.to_string()).collect();
        all.sort();
        video.sort();
        assert_eq!(all, video);
    }
}
