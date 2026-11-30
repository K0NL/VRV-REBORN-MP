//! Watching the library folders while VRV is open, so episodes you add or
//! download show up without a restart (ReadDirectoryChangesW, one thread per
//! folder). It wakes only when names change (files or folders added,
//! renamed or removed), not while a file is still being written.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects};

/// Called on a watcher thread when something in a folder changed.
pub type Changed = Arc<dyn Fn() + Send + Sync>;

struct Dir {
    folder: String,
    /// Event that tells the thread to stop (a HANDLE kept as an integer).
    stop: isize,
    /// Cleared when the thread ends (stopped, or the folder went away).
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub struct Watcher {
    /// The folders it was started for (a folder it couldn't open isn't watched).
    pub folders: Vec<String>,
    dirs: Vec<Dir>,
}

impl Watcher {
    pub fn start(folders: Vec<String>, changed: Changed) -> Watcher {
        let dirs = folders.iter().filter_map(|f| watch_one(f, changed.clone())).collect();
        Watcher { folders, dirs }
    }

    /// Started for exactly these folders and still watching each one that
    /// exists now (one that was missing at start, or went away and came
    /// back, needs a restart).
    pub fn covers(&self, folders: &[String]) -> bool {
        self.folders == folders
            && folders.iter().all(|f| !Path::new(f).is_dir() || self.dirs.iter().any(|d| d.folder == *f && d.alive.load(Ordering::Relaxed)))
    }

    pub fn stop(&mut self) {
        for d in &mut self.dirs {
            unsafe { SetEvent(d.stop as HANDLE) };
            if let Some(t) = d.thread.take() {
                let _ = t.join();
            }
            unsafe { CloseHandle(d.stop as HANDLE) };
        }
        self.dirs.clear();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn watch_one(folder: &str, changed: Changed) -> Option<Dir> {
    let wide: Vec<u16> = folder.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let dir = CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        );
        if dir == INVALID_HANDLE_VALUE {
            return None;
        }
        let stop = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        let io = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        if stop.is_null() || io.is_null() {
            for h in [dir, stop, io] {
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
            return None;
        }
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        // Windows records changes only from the first ReadDirectoryChangesW
        // on, so `start` waits for that call: nothing after it is missed.
        let (armed_tx, armed) = std::sync::mpsc::channel::<()>();
        let (dir_i, stop_i, io_i) = (dir as isize, stop as isize, io as isize);
        let thread = std::thread::Builder::new().name("vrv-library-watch".into()).spawn(move || {
            let (dir, stop, io) = (dir_i as HANDLE, stop_i as HANDLE, io_i as HANDLE);
            // u64s keep the buffer DWORD-aligned, as ReadDirectoryChangesW needs.
            let mut buf = vec![0u64; 8192];
            let mut armed_tx = Some(armed_tx);
            loop {
                let mut ov: OVERLAPPED = std::mem::zeroed();
                ov.hEvent = io;
                ResetEvent(io);
                let ok = ReadDirectoryChangesW(
                    dir,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    1,
                    FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                    std::ptr::null_mut(),
                    &mut ov,
                    None,
                );
                if let Some(tx) = armed_tx.take() {
                    let _ = tx.send(());
                }
                if ok == 0 {
                    break; // not watchable (some network shares), or deleted
                }
                let handles = [stop, io];
                if WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) == WAIT_OBJECT_0 {
                    // Stopping: cancel the read and wait for it, so the buffer
                    // isn't written after it is freed.
                    CancelIoEx(dir, &ov);
                    let mut n = 0u32;
                    GetOverlappedResult(dir, &ov, &mut n, 1);
                    break;
                }
                let mut n = 0u32;
                if GetOverlappedResult(dir, &ov, &mut n, 0) == 0 {
                    // The folder went away while watched (deleted, or its
                    // drive disconnected): one last re-read drops its shows.
                    changed();
                    break;
                }
                // n == 0 means more changes than fit: still a change.
                changed();
            }
            flag.store(false, Ordering::Relaxed);
            CloseHandle(dir);
            CloseHandle(io);
        });
        match thread {
            Ok(t) => {
                let _ = armed.recv_timeout(std::time::Duration::from_secs(2));
                Some(Dir { folder: folder.to_string(), stop: stop_i, alive, thread: Some(t) })
            }
            Err(_) => {
                CloseHandle(dir);
                CloseHandle(stop);
                CloseHandle(io);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("vrv-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Show")).unwrap();
        dir
    }

    fn counter() -> (Changed, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        (
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            }),
            rx,
        )
    }

    #[test]
    fn notices_a_new_episode_and_stops_cleanly() {
        let dir = temp("new");
        let (changed, rx) = counter();
        let folders = vec![dir.to_string_lossy().into_owned()];
        let mut w = Watcher::start(folders.clone(), changed);
        assert_eq!(w.dirs.len(), 1);
        assert!(w.covers(&folders));
        // A new file in a sub-folder.
        let ep = dir.join("Show").join("Show - 02.mkv");
        std::fs::write(&ep, b"x").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).expect("no change seen");
        // Writing more to an existing file doesn't wake it (names only).
        std::thread::sleep(Duration::from_millis(300));
        while rx.try_recv().is_ok() {}
        let mut f = std::fs::OpenOptions::new().append(true).open(&ep).unwrap();
        f.write_all(&[0u8; 4096]).unwrap();
        drop(f);
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err(), "woke for a write");
        let t = Instant::now();
        w.stop();
        assert!(t.elapsed() < Duration::from_secs(2), "stop took {:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_folder_is_skipped_and_picked_up_when_it_appears() {
        let dir = std::env::temp_dir().join(format!("vrv-watch-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folders = vec![dir.to_string_lossy().into_owned()];
        let w = Watcher::start(folders.clone(), Arc::new(|| {}));
        assert!(w.dirs.is_empty());
        assert!(w.covers(&folders), "nothing to watch while it doesn't exist");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!w.covers(&folders), "it exists now: restart to watch it");
        assert!(!w.covers(&[]), "other folders");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_deleted_folder_ends_its_thread_without_spinning() {
        let dir = temp("gone");
        std::fs::write(dir.join("Show").join("Show - 01.mkv"), b"x").unwrap();
        let (changed, rx) = counter();
        let folders = vec![dir.to_string_lossy().into_owned()];
        let mut w = Watcher::start(folders.clone(), changed);
        std::fs::remove_dir_all(&dir).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).expect("no change seen");
        let t = Instant::now();
        while w.dirs[0].alive.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!w.dirs[0].alive.load(Ordering::Relaxed), "still watching a deleted folder");
        let calls = 1 + rx.try_iter().count();
        assert!(calls < 20, "{calls} change calls for one delete");
        assert!(w.covers(&folders), "gone: nothing to re-watch");
        w.stop();
    }
}
