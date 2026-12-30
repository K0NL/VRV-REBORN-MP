//! Deleting files for good: nothing of it goes to the Recycle Bin, so its
//! space is free at once, and it can't be put back. Whoever calls this has
//! shown what goes and was told to.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// A program has this file open.
    InUse(String),
    Other(String),
}

impl Failed {
    pub fn say(&self) -> String {
        match self {
            Failed::InUse(f) => format!("{f} is open in a program, so it couldn't be deleted. Is it playing somewhere?"),
            Failed::Other(e) => format!("It couldn't be deleted: {e}"),
        }
    }
}

/// Every file under a folder, or the file itself, and the folders in it with
/// the innermost first.
fn inside(p: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    let mut next = vec![p.to_path_buf()];
    while let Some(d) = next.pop() {
        match std::fs::symlink_metadata(&d) {
            Ok(m) if m.is_dir() => {
                next.extend(std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()));
                folders.push(d);
            }
            Ok(_) => files.push(d),
            Err(_) => {}
        }
    }
    folders.reverse();
    (files, folders)
}

/// Deletes these for good. A folder can't go while anything in it is open,
/// which a torrent's files are; its files can, so then they go one by one.
pub fn delete(paths: &[PathBuf]) -> Result<(), Failed> {
    let there = || paths.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect::<Vec<_>>();
    // Something that only looks at a file now and then has it open for a
    // moment.
    let mut first = shell::run(there());
    for _ in 0..4 {
        if !matches!(first, Err(Failed::InUse(_))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        first = shell::run(there());
    }
    let left = there();
    if left.is_empty() {
        return Ok(());
    }
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for p in &left {
        let (f, d) = inside(p);
        files.extend(f);
        folders.extend(d);
    }
    let second = shell::run(files);
    // Only what's empty goes this way.
    for d in &folders {
        let _ = std::fs::remove_dir(d);
    }
    match there().first() {
        None => Ok(()),
        Some(p) => Err(second.err().or(first.err()).unwrap_or_else(|| Failed::InUse(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))),
    }
}

#[cfg(windows)]
mod shell {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_SHARING_VIOLATION};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::{
        COPYENGINE_E_ACCESS_DENIED_SRC, COPYENGINE_E_SHARING_VIOLATION_SRC, FOF_NO_UI, FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};

    use super::Failed;

    type Told = Rc<RefCell<Option<(HRESULT, String)>>>;

    /// Hears from Windows what couldn't go, and why.
    #[implement(IFileOperationProgressSink)]
    struct Sink {
        failed: Told,
    }

    fn name(item: &Ref<IShellItem>) -> String {
        let Some(i) = item.as_ref() else { return String::new() };
        // SAFETY: the text is Windows' and is given back to it.
        unsafe {
            let Ok(s) = i.GetDisplayName(SIGDN_NORMALDISPLAY) else { return String::new() };
            let n = s.to_string().unwrap_or_default();
            CoTaskMemFree(Some(s.0 as *const _));
            n
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PostDeleteItem(&self, _: u32, item: Ref<IShellItem>, hr: HRESULT, _: Ref<IShellItem>) -> Result<()> {
            if hr.is_err() {
                self.failed.borrow_mut().get_or_insert((hr, name(&item)));
            }
            Ok(())
        }
        fn StartOperations(&self) -> Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> Result<()> {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> Result<()> {
            Ok(())
        }
    }

    fn work(paths: &[PathBuf], failed: &Told) -> Result<bool> {
        // SAFETY: COM is initialized on this thread for as long as this runs.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Nobody is asked anything: nobody may be at the PC. (Without
            // FOF_ALLOWUNDO nothing goes to the Recycle Bin.)
            op.SetOperationFlags(FOF_NO_UI)?;
            let sink: IFileOperationProgressSink = Sink { failed: failed.clone() }.into();
            let line = op.Advise(&sink)?;
            for p in paths {
                let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None)?;
                op.DeleteItem(&item, None)?;
            }
            let done = op.PerformOperations();
            let _ = op.Unadvise(line);
            done?;
            Ok(!op.GetAnyOperationsAborted()?.as_bool())
        }
    }

    pub fn run(paths: Vec<PathBuf>) -> std::result::Result<(), Failed> {
        if paths.is_empty() {
            return Ok(());
        }
        let thread = std::thread::spawn(move || {
            // SAFETY: a thread of its own, which ends right after.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if com.is_err() {
                return Err(Failed::Other(com.message()));
            }
            let failed = Told::default();
            let done = work(&paths, &failed);
            unsafe { CoUninitialize() };
            let open = [COPYENGINE_E_SHARING_VIOLATION_SRC, COPYENGINE_E_ACCESS_DENIED_SRC, E_ACCESSDENIED, ERROR_SHARING_VIOLATION.to_hresult()];
            match (failed.take(), done) {
                (Some((hr, name)), _) if open.contains(&hr) => Err(Failed::InUse(name)),
                (Some((hr, _)), _) => Err(Failed::Other(hr.message())),
                (None, Err(e)) => Err(Failed::Other(e.message())),
                (None, Ok(true)) => Ok(()),
                (None, Ok(false)) => Err(Failed::Other("Windows stopped it.".into())),
            }
        });
        thread.join().unwrap_or_else(|_| Err(Failed::Other("something went wrong.".into())))
    }
}

#[cfg(not(windows))]
mod shell {
    use super::Failed;
    use std::path::PathBuf;

    pub fn run(paths: Vec<PathBuf>) -> Result<(), Failed> {
        for p in paths {
            let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            r.map_err(|e| Failed::Other(e.to_string()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vrv-erase-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_what_it_was_told() {
        let d = scratch("good");
        std::fs::create_dir_all(d.join("Show").join("Season 1")).unwrap();
        std::fs::write(d.join("Show").join("Season 1").join("01.mkv"), b"x").unwrap();
        std::fs::write(d.join("02.mkv"), b"x").unwrap();
        std::fs::write(d.join("stays.mkv"), b"x").unwrap();
        assert_eq!(delete(&[d.join("Show"), d.join("02.mkv"), d.join("not there")]), Ok(()));
        assert!(!d.join("Show").exists() && !d.join("02.mkv").exists() && d.join("stays.mkv").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// As a torrent has its files open: they may be moved and deleted. One
    /// that a player holds stays, and is named.
    #[cfg(windows)]
    #[test]
    fn what_is_open_stays_and_is_named() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = scratch("open");
        let show = d.join("Show");
        std::fs::create_dir_all(&show).unwrap();
        std::fs::write(show.join("01.mkv"), b"x").unwrap();
        std::fs::write(show.join("02.mkv"), b"x").unwrap();
        let shared = std::fs::File::open(show.join("01.mkv")).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(show.join("02.mkv")).unwrap();
        let r = delete(std::slice::from_ref(&show));
        assert!(matches!(&r, Err(Failed::InUse(n)) if n.starts_with("02")), "{r:?}");
        assert!(show.join("02.mkv").exists());
        drop((held, shared));
        assert_eq!(delete(std::slice::from_ref(&show)), Ok(()));
        assert!(!show.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    /// What's in the drive's Recycle Bin keeps its size.
    #[cfg(windows)]
    #[test]
    fn nothing_goes_to_the_bin() {
        use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
        let d = scratch("bin");
        let f = d.join("large.mkv");
        // Larger than what else may come and go in there meanwhile.
        std::fs::write(&f, vec![7; 32 << 20]).unwrap();
        let drive = windows::core::HSTRING::from(&d.to_string_lossy()[..3]);
        let used = || {
            let mut i = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
            // SAFETY: it says how large it is.
            unsafe { SHQueryRecycleBinW(&drive, &mut i) }.unwrap();
            let size = i.i64Size;
            size
        };
        let before = used();
        assert_eq!(delete(std::slice::from_ref(&f)), Ok(()));
        assert!(!f.exists() && used() - before < 32 << 20);
        let _ = std::fs::remove_dir_all(d);
    }
}
