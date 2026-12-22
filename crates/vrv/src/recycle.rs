//! Deleting as Explorer does it: into the drive's Recycle Bin, from where it
//! can be put back. What's larger than the bin may get Windows deletes for
//! good, without a word where nobody can be asked, and also when it was told
//! to recycle (tried on Windows 11, 2026-12-22). So that's found out
//! beforehand (`bin`), and `delete` stops rather than let it happen.

use std::path::{Path, PathBuf};

/// What the Recycle Bin makes of something this large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    /// It can be put back.
    Keeps,
    /// It can, but the oldest things in there go for good to make room.
    Crowded,
    /// It's more than the bin may hold (bytes).
    TooSmall(u64),
    /// A network drive, a stick, or it's switched off for this drive.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// Windows wouldn't have kept it. It's still where it was.
    NotKept,
    /// A program has this file open.
    InUse(String),
    Other(String),
}

impl Failed {
    pub fn say(&self) -> String {
        match self {
            Failed::NotKept => "Windows wouldn't have kept it in the Recycle Bin, so nothing was deleted.".into(),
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

/// Puts these in the Recycle Bin, or with `keep` off deletes them for good.
/// Gives whether they can be put back. A folder can't be moved while anything
/// in it is open, which a torrent's files are; its files can, so then they go
/// one by one.
pub fn delete(paths: &[PathBuf], keep: bool) -> Result<bool, Failed> {
    let there = || paths.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect::<Vec<_>>();
    if keep {
        let size = |p: &PathBuf| inside(p).0.iter().filter_map(|f| f.symlink_metadata().ok()).map(|m| m.len()).sum();
        let sizes: Vec<(PathBuf, u64)> = there().into_iter().map(|p| (p.clone(), size(&p))).collect();
        if matches!(bin(&sizes), Bin::TooSmall(_) | Bin::None) {
            return Err(Failed::NotKept);
        }
    }
    // Something that only looks at a file now and then has it open for a
    // moment: as one folder it's put back more easily than file by file.
    let mut first = shell::run(there(), keep);
    for _ in 0..4 {
        if !matches!(first, Err(Failed::InUse(_))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        first = shell::run(there(), keep);
    }
    let left = there();
    if left.is_empty() {
        return first.or(Ok(keep));
    }
    if first == Err(Failed::NotKept) {
        return first;
    }
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for p in &left {
        let (f, d) = inside(p);
        files.extend(f);
        folders.extend(d);
    }
    let second = if files.is_empty() { Ok(keep) } else { shell::run(files, keep) };
    // Only what's empty goes this way.
    for d in &folders {
        let _ = std::fs::remove_dir(d);
    }
    match there().first() {
        None => second.or(Ok(keep)),
        Some(p) => Err(second.err().or(first.err()).unwrap_or_else(|| Failed::InUse(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))),
    }
}

/// `paths` with their sizes.
pub fn bin(paths: &[(PathBuf, u64)]) -> Bin {
    let mut drives: Vec<(String, u64)> = Vec::new();
    for (p, n) in paths {
        let Some(d) = shell::drive(p) else { return Bin::None };
        match drives.iter_mut().find(|x| x.0 == d) {
            Some(x) => x.1 += n,
            None => drives.push((d, *n)),
        }
    }
    let mut all = Bin::Keeps;
    for (d, n) in drives {
        match shell::most(&d) {
            None => return Bin::None,
            // (With some room: nobody says how exactly Windows counts.)
            Some(most) if n > most - most / 50 => return Bin::TooSmall(most),
            Some(most) if shell::used(&d) + n > most => all = Bin::Crowded,
            _ => {}
        }
    }
    all
}

#[cfg(windows)]
mod shell {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use windows::Win32::Foundation::{E_ABORT, E_ACCESSDENIED, ERROR_SHARING_VIOLATION};
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::UI::Shell::{
        COPYENGINE_E_ACCESS_DENIED_SRC, COPYENGINE_E_SHARING_VIOLATION_SRC, FOF_NO_UI, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
        IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SHQUERYRBINFO, SHQueryRecycleBinW, SIGDN_NORMALDISPLAY, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };
    use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};

    use super::Failed;

    #[derive(Default)]
    struct Told {
        not_kept: bool,
        /// Something went without coming to the bin.
        gone: bool,
        failed: Option<(HRESULT, String)>,
    }

    /// Hears from Windows what becomes of each thing.
    #[implement(IFileOperationProgressSink)]
    struct Sink {
        keep: bool,
        told: Rc<RefCell<Told>>,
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
        /// Asked before each thing goes. Without this flag it wouldn't go to
        /// the Recycle Bin but be gone: an error here stops it. (It's there,
        /// though, for things that are too large.)
        fn PreDeleteItem(&self, dwflags: u32, _: Ref<IShellItem>) -> Result<()> {
            if self.keep && dwflags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                self.told.borrow_mut().not_kept = true;
                return Err(E_ABORT.into());
            }
            Ok(())
        }
        fn PostDeleteItem(&self, _: u32, item: Ref<IShellItem>, hr: HRESULT, new: Ref<IShellItem>) -> Result<()> {
            let mut told = self.told.borrow_mut();
            if hr.is_err() {
                let n = name(&item);
                told.failed.get_or_insert((hr, n));
            } else if new.as_ref().is_none() {
                told.gone = true;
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

    fn work(paths: &[PathBuf], keep: bool, told: &Rc<RefCell<Told>>) -> Result<bool> {
        // SAFETY: COM is initialized on this thread for as long as this runs.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // Nobody is asked anything: nobody may be at the PC.
            op.SetOperationFlags(if keep { FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD } else { FOF_NO_UI })?;
            let sink: IFileOperationProgressSink = Sink { keep, told: told.clone() }.into();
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

    /// Whether all of it can be put back.
    pub fn run(paths: Vec<PathBuf>, keep: bool) -> std::result::Result<bool, Failed> {
        let thread = std::thread::spawn(move || {
            // SAFETY: a thread of its own, which ends right after.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if com.is_err() {
                return Err(Failed::Other(com.message()));
            }
            let told = Rc::<RefCell<Told>>::default();
            let done = work(&paths, keep, &told);
            unsafe { CoUninitialize() };
            let told = told.take();
            if told.not_kept {
                return Err(Failed::NotKept);
            }
            let open = [COPYENGINE_E_SHARING_VIOLATION_SRC, COPYENGINE_E_ACCESS_DENIED_SRC, E_ACCESSDENIED, ERROR_SHARING_VIOLATION.to_hresult()];
            match (told.failed, done) {
                (Some((hr, name)), _) if open.contains(&hr) => Err(Failed::InUse(name)),
                (Some((hr, _)), _) => Err(Failed::Other(hr.message())),
                (None, Err(e)) => Err(Failed::Other(e.message())),
                (None, Ok(true)) => Ok(keep && !told.gone),
                (None, Ok(false)) => Err(Failed::Other("Windows stopped it.".into())),
            }
        });
        thread.join().unwrap_or_else(|_| Err(Failed::Other("something went wrong.".into())))
    }

    fn text(w: &[u16]) -> String {
        String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
    }

    /// "F:\", or where a drive is mounted in a folder.
    pub fn drive(p: &Path) -> Option<String> {
        let mut w = [0u16; 512];
        // SAFETY: the buffer is as long as it says.
        unsafe { GetVolumePathNameW(&HSTRING::from(p.as_os_str()), &mut w) }.ok()?;
        Some(text(&w)).filter(|t| !t.is_empty())
    }

    /// The most bytes its Recycle Bin takes. None: it has none.
    pub fn most(drive: &str) -> Option<u64> {
        const FIXED: u32 = 3;
        let root = HSTRING::from(drive);
        let mut w = [0u16; 64];
        let mut total = 0u64;
        // SAFETY: plain questions, with buffers of the sizes given.
        unsafe {
            if GetDriveTypeW(&root) != FIXED {
                return None;
            }
            GetVolumeNameForVolumeMountPointW(&root, &mut w).ok()?;
            GetDiskFreeSpaceExW(&root, None, Some(&mut total), None).ok()?;
        }
        let volume = text(&w);
        let id = &volume[volume.find('{')?..=volume.find('}')?];
        let set = |what: &str| {
            let (mut v, mut n) = (0u32, 4u32);
            let key = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{id}"));
            // SAFETY: a number goes into a number.
            unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &HSTRING::from(what), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut n)) }.is_ok().then_some(v)
        };
        if set("NukeOnDelete") == Some(1) {
            return None;
        }
        // Not used yet: Windows' own share of the drive, a tenth of the first
        // 40 GB and a twentieth of the rest.
        const MB: u64 = 1 << 20;
        let usual = || total / 20 + total.min(40 * 1024 * MB) / 20;
        Some(set("MaxCapacity").map_or_else(usual, |m| u64::from(m) * MB))
    }

    /// What's in it now.
    pub fn used(drive: &str) -> u64 {
        let mut i = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        // SAFETY: it says how large it is.
        let asked = unsafe { SHQueryRecycleBinW(&HSTRING::from(drive), &mut i) };
        // (It's a packed struct on 32 bits.)
        let size = i.i64Size;
        if asked.is_ok() { u64::try_from(size).unwrap_or(0) } else { 0 }
    }
}

/// Elsewhere there's no bin every system has.
#[cfg(not(windows))]
mod shell {
    use super::Failed;
    use std::path::{Path, PathBuf};

    pub fn run(paths: Vec<PathBuf>, keep: bool) -> Result<bool, Failed> {
        if keep {
            return Err(Failed::NotKept);
        }
        for p in paths {
            let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            r.map_err(|e| Failed::Other(e.to_string()))?;
        }
        Ok(false)
    }

    pub fn drive(_: &Path) -> Option<String> {
        None
    }

    pub fn most(_: &str) -> Option<u64> {
        None
    }

    pub fn used(_: &str) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vrv-recycle-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn deletes_for_good_when_told_to() {
        let d = scratch("good");
        std::fs::create_dir_all(d.join("Show").join("Season 1")).unwrap();
        std::fs::write(d.join("Show").join("Season 1").join("01.mkv"), b"x").unwrap();
        std::fs::write(d.join("02.mkv"), b"x").unwrap();
        std::fs::write(d.join("stays.mkv"), b"x").unwrap();
        assert_eq!(delete(&[d.join("Show"), d.join("02.mkv"), d.join("not there")], false), Ok(false));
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
        let r = delete(std::slice::from_ref(&show), false);
        assert!(matches!(&r, Err(Failed::InUse(n)) if n.starts_with("02")), "{r:?}");
        assert!(show.join("02.mkv").exists());
        drop((held, shared));
        assert_eq!(delete(std::slice::from_ref(&show), false), Ok(false));
        assert!(!show.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(windows)]
    #[test]
    fn a_drives_bin() {
        let d = std::env::temp_dir();
        let drive = shell::drive(&d).unwrap();
        assert!(drive.ends_with('\\'));
        let most = shell::most(&drive).unwrap();
        assert!(most > 1 << 30, "{most}");
        assert!(matches!(bin(&[(d.clone(), 1)]), Bin::Keeps | Bin::Crowded));
        assert_eq!(bin(&[(d.clone(), most / 2), (d.clone(), most / 2)]), Bin::TooSmall(most));
        // Nothing larger than that is tried: Windows would drop it.
        let big = scratch("big").join("large.mkv");
        let f = std::fs::File::create(&big).unwrap();
        let _ = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&big).output();
        f.set_len(most + 1).unwrap();
        drop(f);
        assert_eq!(delete(std::slice::from_ref(&big), true), Err(Failed::NotKept));
        assert!(big.exists());
        let _ = std::fs::remove_dir_all(big.parent().unwrap());
    }

    /// Puts something in this PC's Recycle Bin, so it's run by hand:
    /// VRV_TEST_BIN is a folder for it.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn into_the_real_bin() {
        let d = PathBuf::from(std::env::var_os("VRV_TEST_BIN").expect("a folder"));
        let show = d.join("VRV test show");
        std::fs::create_dir_all(show.join("Season 1")).unwrap();
        std::fs::write(show.join("Season 1").join("01.mkv"), vec![7; 3000]).unwrap();
        let before = shell::used(&shell::drive(&d).unwrap());
        // Open as a torrent has it: its files go one by one.
        let f = std::fs::File::open(show.join("Season 1").join("01.mkv")).unwrap();
        println!("open: {:?}, there: {}", delete(std::slice::from_ref(&show), true), show.exists());
        drop(f);
        std::fs::create_dir_all(show.join("Season 2")).unwrap();
        std::fs::write(show.join("Season 2").join("01.mkv"), vec![7; 5000]).unwrap();
        println!("closed: {:?}, there: {}", delete(std::slice::from_ref(&show), true), show.exists());
        println!("in the bin: {} bytes more", shell::used(&shell::drive(&d).unwrap()) - before);
        // Larger than the bin may get (it takes no room on the disk).
        let big = d.join("VRV test, too large.mkv");
        let f = std::fs::File::create(&big).unwrap();
        let _ = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&big).output();
        f.set_len(shell::most(&shell::drive(&d).unwrap()).unwrap() + (1 << 30)).unwrap();
        drop(f);
        println!("too large: {:?}, there: {}", delete(std::slice::from_ref(&big), true), big.exists());
        println!("too large, past the check: {:?}, there: {}", shell::run(vec![big.clone()], true), big.exists());
        let _ = std::fs::remove_file(big);
    }
}
