#[cfg(windows)]
pub fn mark_file_sparse(f: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::{
        Win32::Foundation::HANDLE, Win32::System::IO::DeviceIoControl,
        Win32::System::Ioctl::FSCTL_SET_SPARSE,
    };

    let handle = HANDLE(f.as_raw_handle());

    unsafe { DeviceIoControl(handle, FSCTL_SET_SPARSE, None, 0, None, 0, None, None).is_ok() }
}

/// VRV: zeroes `offset..offset + len` of a file. In a sparse file this frees the clusters
/// wholly inside the range, so a stream cache that forgets pieces gets its disk space back.
/// The range is clamped to the file's length, so the file never grows.
#[cfg(windows)]
pub fn zero_range(f: &std::fs::File, offset: u64, len: u64) -> anyhow::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::{
        Win32::Foundation::HANDLE,
        Win32::System::IO::DeviceIoControl,
        Win32::System::Ioctl::{FILE_ZERO_DATA_INFORMATION, FSCTL_SET_ZERO_DATA},
    };

    let end = (offset + len).min(f.metadata()?.len());
    if end <= offset {
        return Ok(());
    }
    let info = FILE_ZERO_DATA_INFORMATION {
        FileOffset: i64::try_from(offset)?,
        BeyondFinalZero: i64::try_from(end)?,
    };
    let mut returned = 0u32;
    let handle = HANDLE(f.as_raw_handle());
    unsafe {
        DeviceIoControl(
            handle,
            FSCTL_SET_ZERO_DATA,
            Some(&info as *const FILE_ZERO_DATA_INFORMATION as *const core::ffi::c_void),
            std::mem::size_of::<FILE_ZERO_DATA_INFORMATION>() as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )?;
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use std::io::{Read, Seek, SeekFrom, Write};

    #[test]
    fn zero_range_zeroes_only_the_range_and_never_grows_the_file() {
        let dir = tempfile::TempDir::with_prefix("zero_range").unwrap();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(dir.path().join("f"))
            .unwrap();
        assert!(super::mark_file_sparse(&f));
        let mib = 1usize << 20;
        let data: Vec<u8> = (0..4 * mib).map(|i| (i % 251) as u8 + 1).collect();
        f.write_all(&data).unwrap();

        super::zero_range(&f, mib as u64, 2 * mib as u64).unwrap();
        // Past the end: only up to the end is zeroed.
        super::zero_range(&f, (4 * mib - 10) as u64, mib as u64).unwrap();

        let mut back = Vec::new();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.read_to_end(&mut back).unwrap();
        assert_eq!(back.len(), data.len(), "the file grew or shrank");
        assert_eq!(&back[..mib], &data[..mib]);
        assert!(back[mib..3 * mib].iter().all(|b| *b == 0));
        assert_eq!(&back[3 * mib..4 * mib - 10], &data[3 * mib..4 * mib - 10]);
        assert!(back[4 * mib - 10..].iter().all(|b| *b == 0));
    }
}
