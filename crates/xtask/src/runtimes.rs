//! `cargo xtask runtimes`: installs NVIDIA's own parts for VRV's effects into
//! <root>\runtime_local, with the same code as Settings → NVIDIA features in
//! the app (crate nvsetup): every file must carry a valid NVIDIA Authenticode
//! signature and match its SHA-256.
//!
//! From NVIDIA:
//!   DLSS SDK 310.9.16   github.com/NVIDIA/DLSS @ 9981c635 (taken from
//!                       <root>\sdk-src\DLSS when it's there, else downloaded)
//!   RTX Video SDK 1.1.0 developer.nvidia.com/rtx-video-sdk (needs an NVIDIA developer sign-in)
//!   nvidia-vfx 0.2.0.0  pypi.nvidia.com, cp311 win_amd64 wheel (VFG + Video Effects SR)
//!
//!   --rtx-sdk-zip F   default: the newest rtx_video_sdk*.zip in %USERPROFILE%\Downloads
//!   --vfx-wheel F     default <root>\downloads\nvidia_vfx-0.2.0.0-cp311-cp311-win_amd64.whl
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use crate::util::{copy, mkdir};
use crate::{Args, Result};

pub fn run(args: &Args) -> Result {
    let root = args.root();
    let dl = root.join("downloads");
    mkdir(&dl)?;
    let sdk_zip = match args.value("rtx-sdk-zip") {
        Some(f) => PathBuf::from(f),
        None => {
            let downloads = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Downloads");
            nvsetup::find_sdk_zip(&downloads).ok_or_else(|| {
                format!(
                    "no RTX Video SDK zip in {}: download it from {} (free NVIDIA Developer sign-in), or pass --rtx-sdk-zip",
                    downloads.display(),
                    nvsetup::RTX_SDK_PAGE
                )
            })?
        }
    };
    // A wheel given elsewhere goes into the cache, where nvsetup looks for it.
    if let Some(w) = args.value("vfx-wheel").map(PathBuf::from) {
        let cached = dl.join(nvsetup::WHEEL_NAME);
        if w != cached {
            copy(&w, &cached)?;
        }
    }
    let cancel = AtomicBool::new(false);
    let mut quiet = |_: u64, _: u64| {};
    let local_dlss = root.join(r"sdk-src\DLSS\lib\Windows_x86_64\rel");
    nvsetup::install_dlss(&root, &dl, Some(&local_dlss), &mut quiet, &cancel)?;
    nvsetup::install_vfx(&root, &dl, true, &mut quiet, &cancel)?;
    nvsetup::install_rtx_sdk(&root, &sdk_zip, &dl)?;
    nvsetup::write_manifest(&root)?;
    eprintln!("installed the NVIDIA runtime files into {}", nvsetup::nvidia_dir(&root).display());
    Ok(())
}
