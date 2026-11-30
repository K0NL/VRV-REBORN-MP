//! The NVIDIA runtime components Veyra's engine loads, and how VRV installs
//! them. NVIDIA licenses them separately, so VRV doesn't ship them: the app
//! (Settings → NVIDIA features) and `cargo xtask runtimes` fetch them from
//! NVIDIA and install them with this crate.
//!
//!   DLSS 310.9.16        NVIDIA's GitHub (github.com/NVIDIA/DLSS @ 9981c635)
//!   nvidia-vfx 0.2.0.0   NVIDIA's package server (pypi.nvidia.com)
//!   RTX Video SDK 1.1.0  developer.nvidia.com: NVIDIA asks for a (free) NVIDIA
//!                        Developer sign-in before the download, so the user
//!                        downloads the zip and VRV installs it from there.
//!   DLSS NR 310.8.0.0    not offered for download by NVIDIA: VRV copies the
//!                        signed file from a copy on this PC (Veyra's release
//!                        carries it). RTX 50 only; see `install_nr`.
//!
//! Files go where Veyra looks (src/base/RuntimePaths.cpp):
//! <root>\runtime_local\nvidia, <root> being the first of the exe's folder and
//! its parents that holds runtime_local. Every file must carry a valid NVIDIA
//! Authenticode signature and match the SHA-256 pinned below: the builds
//! Veyra's runtime lock lists and VRV was tested with.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

pub type Result<T = ()> = std::result::Result<T, String>;

/// NVIDIA's RTX Video SDK page with the Download button (sign-in first).
pub const RTX_SDK_PAGE: &str = "https://developer.nvidia.com/rtx-video-sdk/getting-started";
/// The download's name starts with this (NVIDIA serves rtx_video_sdk_v1.1.0.zip).
pub const RTX_SDK_PREFIX: &str = "rtx_video_sdk";

const DLSS_URL: &str = "https://raw.githubusercontent.com/NVIDIA/DLSS/9981c635/lib/Windows_x86_64/rel/";
pub const WHEEL_URL: &str = "https://pypi.nvidia.com/nvidia-vfx/nvidia_vfx-0.2.0.0-cp311-cp311-win_amd64.whl";
pub const WHEEL_NAME: &str = "nvidia_vfx-0.2.0.0-cp311-cp311-win_amd64.whl";
const WHEEL_SHA: &str = "5AAF6A42BC6B6DBBF52FCB714194C994A6893CBBF7ADA38BC2165A1F83E4A6FC";
const WHEEL_SIZE: u64 = 435_809_365;

/// A component the user installs as one piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Dlss,
    Vfx,
    RtxSdk,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Dlss, Part::Vfx, Part::RtxSdk];

    pub fn name(self) -> &'static str {
        match self {
            Part::Dlss => "NVIDIA DLSS 310.9.16",
            Part::Vfx => "NVIDIA Video Effects (nvidia-vfx 0.2.0.0)",
            Part::RtxSdk => "NVIDIA RTX Video SDK 1.1",
        }
    }

    /// What it turns on in VRV.
    pub fn unlocks(self) -> &'static str {
        match self {
            Part::Dlss => "DLSS upscaling, DLAA anti-aliasing, DLSS Frame Generation",
            Part::Vfx => "NVIDIA VFG frame generation, RTX Video SR High bitrate / Streaming",
            Part::RtxSdk => "RTX Video Super Resolution (Standard), Smart SR, RTX Video HDR",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Part::Dlss => "from NVIDIA's GitHub",
            Part::Vfx => "from NVIDIA's package server",
            Part::RtxSdk => "from developer.nvidia.com (free NVIDIA Developer sign-in)",
        }
    }

    /// Download size, MB.
    pub fn size_mb(self) -> u32 {
        match self {
            Part::Dlss => 110,
            Part::Vfx => 416,
            Part::RtxSdk => 61,
        }
    }

    fn files(self) -> &'static [Pin] {
        match self {
            Part::Dlss => &DLSS,
            Part::Vfx => &VFX,
            Part::RtxSdk => &SDK,
        }
    }
}

/// A runtime file: its path in the source, its place under nvidia\, size, SHA-256.
struct Pin {
    from: &'static str,
    to: &'static str,
    size: u64,
    sha: &'static str,
}

const DLSS: [Pin; 3] = [
    Pin { from: "nvngx_dlss.dll", to: "nvngx_dlss.dll", size: 58_956_912, sha: "D00B5B0AB29C3CA101B70C3A5ECB3A01B7EF33766A3383A28A18623083E6123E" },
    Pin { from: "nvngx_dlssg.dll", to: "nvngx_dlssg.dll", size: 7_506_544, sha: "8D59D49B36410DD6B62FEF2503A5871D347415BD85D943FA0848563A95DD50C7" },
    Pin { from: "nvngx_dlssd.dll", to: "nvngx_dlssd.dll", size: 48_343_664, sha: "B49435AE346F227FEAFE7BBE937D88277EA0EE7323975EC06488F377FDB46CEE" },
];

// The 9 NPP libraries in the wheel are left out, as Veyra does.
const VFX: [Pin; 7] = [
    Pin { from: "nvvfx/libs/NVVideoEffects.dll", to: r"vfg\NVVideoEffects.dll", size: 104_560, sha: "C6B042FC57BDB6BEA88C9C52CB951582377D3F1643ACF52A52D197195A1EA8F4" },
    Pin { from: "nvvfx/libs/NVCVImage.dll", to: r"vfg\NVCVImage.dll", size: 2_694_256, sha: "689A64586C804468127647B7ED24ACC36A9A9780502FFE95AD11AA4FE3286A39" },
    Pin { from: "nvvfx/libs/nvngxruntime.dll", to: r"vfg\nvngxruntime.dll", size: 83_568, sha: "D2DBD1993000A2EED2C7AD8CD417FFC738EA180003DAACF190E737121869D637" },
    Pin { from: "nvvfx/libs/cudart64_12.dll", to: r"vfg\cudart64_12.dll", size: 584_304, sha: "663B5FE65AA6C654B8B085A879F49DEB19F2CB033B8F2FF8DFFD06CDEFE0D1DB" },
    Pin { from: "nvvfx/libs/nvVFXVideoFrameGeneration.dll", to: r"vfg\nvVFXVideoFrameGeneration.dll", size: 207_321_712, sha: "270CF4FFF9329908F9770D306CB51B910EE04323AF5520CD02A98A2E22ABA795" },
    Pin { from: "nvvfx/libs/nvVFXVideoSuperRes.dll", to: r"vfg\nvVFXVideoSuperRes.dll", size: 42_608, sha: "93601175949D0F5B5C033D6C9E58CA465A45EF1DD961EAEA34D4FFB979F72850" },
    Pin { from: "nvvfx/libs/nvngx_vsr.dll", to: r"vfg\nvngx_vsr.dll", size: 59_120_752, sha: "0CC98643A76C05CA6D73EC81A898D545B18E5C080667D72854A1BFAEBD56E1ED" },
];

// The zip also holds arm64 and debug ("dev") builds: only x64 release is used.
const SDK: [Pin; 2] = [
    Pin { from: "bin/Windows/x64/rel/nvngx_vsr.dll", to: "nvngx_vsr.dll", size: 19_140_144, sha: "C3D88EEA5FF7A548EDEFA66414CF6E77464D0947277C904F324DD23ABF58A1ED" },
    Pin { from: "bin/Windows/x64/rel/nvngx_truehdr.dll", to: "nvngx_truehdr.dll", size: 3_955_752, sha: "9A80575F247190C05FE80EAC0C4BAA1D0D4D932348F26808310B5EC4BF9EEB4B" },
];

/// DLSS NR, the DLSS 5 neural noise reduction Veyra runs as "NR": NVIDIA's
/// signed 310.8.0.0 build (the one Veyra's runtime lock pins), in the slot
/// Veyra's engine reads for NVIDIA's original. The community-modified builds
/// (unsigned, or with a broken signature) are refused like any other file.
const NR: Pin = Pin { from: "nvngx_dlssnr.dll", to: r"nr-original\nvngx_dlssnr.dll", size: 165_840_496, sha: "E16BCF15E16E13F527491CDF7845B2FE6521A738D8F7C9C721866A8496E1FC8E" };

/// DLSS NR is in place with its expected size (checked when installed).
pub fn nr_installed(root: &Path) -> bool {
    std::fs::metadata(nvidia_dir(root).join(NR.to)).is_ok_and(|m| m.len() == NR.size)
}

/// NVIDIA's DLSS NR in a Veyra install on this PC, newest version first:
/// <local app data>\Programs\Veyra (NVIDIA)\versions\<v>\runtime\experimental\nr-original.
/// Only the size is looked at here; installing checks the rest.
pub fn find_nr(local_app_data: &Path) -> Option<PathBuf> {
    let versions = local_app_data.join(r"Programs\Veyra (NVIDIA)\versions");
    let key = |p: &Path| -> Vec<u32> {
        p.file_name().map(|n| n.to_string_lossy().split('.').map(|x| x.parse().unwrap_or(0)).collect()).unwrap_or_default()
    };
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(&versions)
        .ok()?
        .flatten()
        .map(|e| (key(&e.path()), e.path().join(r"runtime\experimental\nr-original\nvngx_dlssnr.dll")))
        .filter(|(_, f)| std::fs::metadata(f).is_ok_and(|m| m.len() == NR.size))
        .collect();
    found.sort();
    found.pop().map(|f| f.1)
}

/// Installs DLSS NR from a copy on this PC: the same checks as every NVIDIA
/// file (size, pinned SHA-256, NVIDIA's signature), then into nr-original.
pub fn install_nr(root: &Path, src: &Path) -> Result {
    place(root, &NR, src).map_err(|e| {
        if e.contains("SHA-256") {
            format!("this isn't NVIDIA's signed DLSS NR 310.8.0.0, the build VRV uses (community-modified builds aren't accepted) ({e})")
        } else {
            e
        }
    })?;
    let _ = write_manifest(root);
    Ok(())
}

/// Veyra's applicationRoot(): the first of `exe_dir` and up to five parents
/// that holds runtime_local; `exe_dir` itself when none does.
pub fn app_root(exe_dir: &Path) -> PathBuf {
    let mut candidate = exe_dir.to_path_buf();
    for _ in 0..6 {
        if candidate.join("runtime_local").exists() {
            return candidate;
        }
        match candidate.parent() {
            Some(p) if p != candidate => candidate = p.to_path_buf(),
            _ => break,
        }
    }
    exe_dir.to_path_buf()
}

pub fn nvidia_dir(root: &Path) -> PathBuf {
    root.join("runtime_local").join("nvidia")
}

/// Every file of `part` is in place with its expected size (the signature and
/// hash were checked when it was installed).
pub fn installed(root: &Path, part: Part) -> bool {
    let dir = nvidia_dir(root);
    part.files().iter().all(|p| std::fs::metadata(dir.join(p.to)).is_ok_and(|m| m.len() == p.size))
}

/// VRV can write its runtime folder (not the case when installed for all users).
pub fn writable(root: &Path) -> bool {
    let dir = root.join("runtime_local");
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let probe = dir.join(".vrv-write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// Download progress: (bytes done, bytes total) of the part being installed.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64);

/// DLSS: downloads the three DLLs from NVIDIA's GitHub into `cache` (or takes
/// them from `local` when they are already there with the right hash).
pub fn install_dlss(root: &Path, cache: &Path, local: Option<&Path>, progress: Progress, cancel: &AtomicBool) -> Result {
    mkdir(cache)?;
    let total: u64 = DLSS.iter().map(|p| p.size).sum();
    let mut base = 0;
    for pin in &DLSS {
        let from_local = local.map(|d| d.join(pin.from)).filter(|f| sha256(f).is_ok_and(|h| h == pin.sha));
        let src = match from_local {
            Some(f) => f,
            None => {
                let to = cache.join(pin.from);
                if !sha256(&to).is_ok_and(|h| h == pin.sha) {
                    download(&format!("{DLSS_URL}{}", pin.from), &to, pin.sha, &mut |d, _| progress(base + d, total), cancel)?;
                }
                to
            }
        };
        place(root, pin, &src)?;
        base += pin.size;
        progress(base, total);
    }
    let _ = write_manifest(root);
    Ok(())
}

/// nvidia-vfx: downloads the wheel (a zip) into `cache` unless it is already
/// there, then takes the seven runtime DLLs and NVIDIA's licences out of it.
/// `keep_wheel` = false deletes the 416 MB wheel afterwards.
pub fn install_vfx(root: &Path, cache: &Path, keep_wheel: bool, progress: Progress, cancel: &AtomicBool) -> Result {
    mkdir(cache)?;
    let wheel = cache.join(WHEEL_NAME);
    if !(std::fs::metadata(&wheel).is_ok_and(|m| m.len() == WHEEL_SIZE) && sha256(&wheel).is_ok_and(|h| h == WHEEL_SHA)) {
        download(WHEEL_URL, &wheel, WHEEL_SHA, progress, cancel)?;
    }
    let mut zip = open_zip(&wheel)?;
    for pin in &VFX {
        let tmp = cache.join(format!("{}.tmp", file_name(pin.from)));
        extract(&mut zip, |name| name == pin.from, &tmp)?.ok_or_else(|| format!("{WHEEL_NAME} has no {}", pin.from))?;
        let placed = place(root, pin, &tmp);
        let _ = std::fs::remove_file(&tmp);
        placed?;
    }
    let licences = root.join(r"runtime_local\licenses\nvidia-vfx");
    let prefix = "nvidia_vfx-0.2.0.0.dist-info/licenses/";
    let names: Vec<String> = zip.file_names().filter(|n| n.starts_with(prefix) && !n.ends_with('/')).map(String::from).collect();
    for name in names {
        let to = licences.join(name[prefix.len()..].replace('/', "\\"));
        extract(&mut zip, |n| n == name, &to)?;
    }
    drop(zip);
    if !keep_wheel {
        let _ = std::fs::remove_file(&wheel);
    }
    let _ = write_manifest(root);
    Ok(())
}

/// The RTX Video SDK zip the user downloaded from NVIDIA: takes the x64 release
/// nvngx_vsr.dll and nvngx_truehdr.dll (and NVIDIA's licence) out of it.
pub fn install_rtx_sdk(root: &Path, zip_path: &Path, cache: &Path) -> Result {
    mkdir(cache)?;
    let mut zip = open_zip(zip_path)?;
    for pin in &SDK {
        let want = pin.from.to_ascii_lowercase();
        let tmp = cache.join(format!("{}.tmp", file_name(pin.from)));
        let found = extract(&mut zip, |name| name.replace('\\', "/").to_ascii_lowercase().ends_with(&want), &tmp)?;
        if found.is_none() {
            return Err(format!(
                "{} isn't the RTX Video SDK zip (no {} inside). Download it from {RTX_SDK_PAGE}",
                zip_path.display(),
                pin.from
            ));
        }
        let placed = place(root, pin, &tmp);
        let _ = std::fs::remove_file(&tmp);
        placed.map_err(|e| {
            if e.contains("SHA-256") {
                format!("this RTX Video SDK isn't version 1.1.0, the one VRV is tested with ({e})")
            } else {
                e
            }
        })?;
    }
    let licence = root.join(r"runtime_local\licenses\rtx-video-sdk\NVIDIA_RTX_Video_SDK_License.pdf");
    extract(&mut zip, |name| name.to_ascii_lowercase().ends_with("nvidia_rtx_video_sdk_license.pdf"), &licence)?;
    let _ = write_manifest(root);
    Ok(())
}

/// The finished RTX Video SDK download in `dir` (newest first), if there is
/// one. Browsers keep an unfinished download under another name (.crdownload)
/// or next to a .part file; those are skipped.
pub fn find_sdk_zip(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let ok = name.starts_with(RTX_SDK_PREFIX) && name.ends_with(".zip") && !dir.join(format!("{}.part", e.file_name().to_string_lossy())).exists();
            let meta = e.metadata().ok()?;
            (ok && meta.is_file()).then(|| (meta.modified().unwrap_or(std::time::UNIX_EPOCH), e.path()))
        })
        .collect();
    found.sort();
    found.pop().map(|f| f.1)
}

/// NGX project identity (as Veyra's scripts/stage-runtime.ps1): every NGX
/// feature (DLSS SR/FG, DLAA, RTX Video HDR) reads it before it starts;
/// without it Veyra turns SR off ("ngx-local.json missing"). Created once,
/// with a random project id per install.
pub fn ensure_ngx_identity(root: &Path) -> Result {
    let ngx = root.join(r"runtime_local\config\ngx-local.json");
    if ngx.is_file() {
        return Ok(());
    }
    mkdir(ngx.parent().unwrap())?;
    let id = windows::core::GUID::new().map_err(|e| e.to_string())?;
    let id = format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
        id.data1,
        id.data2,
        id.data3,
        id.data4[0],
        id.data4[1],
        id.data4[2..].iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let text = serde_json::to_string_pretty(&serde_json::json!({ "ngxProjectId": id, "engineType": "custom", "engineVersion": "VRV-REBORN-MP-1.0" })).unwrap();
    std::fs::write(&ngx, text).map_err(|e| format!("{}: {e}", ngx.display()))
}

/// runtime_local\vrv-runtime-manifest.json: what is installed, from where.
pub fn write_manifest(root: &Path) -> Result {
    let dir = nvidia_dir(root);
    let mut files = Vec::new();
    for part in Part::ALL {
        for pin in part.files() {
            let path = dir.join(pin.to);
            if std::fs::metadata(&path).is_ok_and(|m| m.len() == pin.size) {
                files.push(serde_json::json!({
                    "file": format!(r"nvidia\{}", pin.to),
                    "version": sign::file_version(&path).unwrap_or_default(),
                    "size": pin.size,
                    "sha256": pin.sha,
                    "signer": "NVIDIA Corporation",
                }));
            }
        }
    }
    if nr_installed(root) {
        files.push(serde_json::json!({
            "file": format!(r"nvidia\{}", NR.to),
            "version": sign::file_version(&dir.join(NR.to)).unwrap_or_default(),
            "size": NR.size,
            "sha256": NR.sha,
            "signer": "NVIDIA Corporation",
            "source": "a copy on this PC (NVIDIA doesn't offer DLSS NR for download)",
        }));
    }
    let doc = serde_json::json!({
        "sources": [
            "NVIDIA DLSS SDK 310.9.16 (github.com/NVIDIA/DLSS@9981c635)",
            "NVIDIA RTX Video SDK 1.1.0 (developer.nvidia.com)",
            format!("nvidia-vfx 0.2.0.0 cp311 win_amd64 (sha256 {})", WHEEL_SHA.to_ascii_lowercase()),
        ],
        "files": files,
    });
    let path = root.join(r"runtime_local\vrv-runtime-manifest.json");
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).map_err(|e| format!("{}: {e}", path.display()))
}

// ---------------------------------------------------------------- helpers

pub fn sha256(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn mkdir(dir: &Path) -> Result {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Checks a file (size, pinned SHA-256, valid NVIDIA signature), then moves it
/// into place under nvidia\ (copy beside it, then rename over).
fn place(root: &Path, pin: &Pin, src: &Path) -> Result {
    let size = std::fs::metadata(src).map(|m| m.len()).map_err(|e| format!("{}: {e}", src.display()))?;
    let hash = sha256(src)?;
    if size != pin.size || hash != pin.sha {
        return Err(format!("{}: SHA-256 {hash} ({size} bytes) does not match the expected {}", file_name(pin.from), pin.sha));
    }
    let signer = sign::signer(src)?;
    if signer != "NVIDIA Corporation" {
        return Err(format!("{} is not signed by NVIDIA (signer: {signer})", file_name(pin.from)));
    }
    let dst = nvidia_dir(root).join(pin.to);
    mkdir(dst.parent().unwrap())?;
    let tmp = dst.with_extension("new");
    std::fs::copy(src, &tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e} (close VRV's video first if it is playing)", dst.display())
    })
}

/// Streams `url` into `to` through a .part file, checking the SHA-256 at the end
/// (`sha` in upper-case hex). VRV's updater uses it for release installers too.
pub fn download(url: &str, to: &Path, sha: &str, progress: Progress, cancel: &AtomicBool) -> Result {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).timeout_read(Duration::from_secs(60)).build();
    let resp = agent.get(url).call().map_err(|e| format!("download {url}: {e}"))?;
    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let part = PathBuf::from(format!("{}.part", to.display()));
    let mut file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut reader = resp.into_reader();
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let fail = |part: &Path, e: String| {
        let _ = std::fs::remove_file(part);
        Err(e)
    };
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            return fail(&part, "cancelled".into());
        }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(file);
                return fail(&part, format!("download {url}: {e}"));
            }
        };
        if n == 0 {
            break;
        }
        if let Err(e) = file.write_all(&buf[..n]) {
            drop(file);
            return fail(&part, format!("{}: {e}", part.display()));
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total.max(done));
    }
    drop(file);
    let got = hex(&hasher.finalize());
    if got != sha {
        return fail(&part, format!("download {url}: SHA-256 {got} does not match the expected {sha}"));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    zip::ZipArchive::new(f).map_err(|e| format!("{}: not a readable zip ({e})", path.display()))
}

/// Writes the first entry whose name `matches` to `to`; Ok(None) when none does.
fn extract(zip: &mut zip::ZipArchive<std::fs::File>, matches: impl Fn(&str) -> bool, to: &Path) -> Result<Option<()>> {
    let Some(index) = (0..zip.len()).find(|&i| zip.name_for_index(i).is_some_and(|n| matches(n))) else {
        return Ok(None);
    };
    let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
    mkdir(to.parent().unwrap())?;
    let mut out = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(Some(()))
}

/// Authenticode signer and file version, through Windows' own APIs.
pub mod sign {
    use std::ffi::c_void;
    use std::path::Path;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
    use windows::Win32::Security::WinTrust::*;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::core::{PCWSTR, w};

    use crate::Result;

    fn wide(p: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// The signer's name when the file's Authenticode signature is valid
    /// (WinVerifyTrust, no revocation lookups); an error otherwise.
    pub fn signer(path: &Path) -> Result<String> {
        let file = wide(path);
        let mut info = WINTRUST_FILE_INFO { cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: PCWSTR(file.as_ptr()), ..Default::default() };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = unsafe { WinVerifyTrust(HWND(-1isize as *mut c_void), &mut action, &mut data as *mut _ as *mut c_void) };
        let mut name = String::new();
        if status == 0 {
            unsafe {
                let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
                let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
                if !sgnr.is_null() {
                    let cert = WTHelperGetProvCertFromChain(sgnr, 0);
                    if !cert.is_null() {
                        let mut buf = [0u16; 256];
                        let n = CertGetNameStringW((*cert).pCert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf));
                        name = String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]);
                    }
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        unsafe { WinVerifyTrust(HWND(-1isize as *mut c_void), &mut action, &mut data as *mut _ as *mut c_void) };
        if status != 0 {
            return Err(format!("{}: no valid signature (0x{:08X})", path.display(), status as u32));
        }
        Ok(name)
    }

    /// The FileVersion string resource (what Explorer and PowerShell show).
    pub fn file_version(path: &Path) -> Option<String> {
        let file = wide(path);
        unsafe {
            let size = GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            GetFileVersionInfoW(PCWSTR(file.as_ptr()), None, size, buf.as_mut_ptr() as *mut c_void).ok()?;
            let (mut ptr, mut len) = (std::ptr::null_mut::<c_void>(), 0u32);
            if !VerQueryValueW(buf.as_ptr() as *const c_void, w!("\\VarFileInfo\\Translation"), &mut ptr, &mut len).as_bool() || len < 4 {
                return None;
            }
            let lang = *(ptr as *const u16);
            let page = *(ptr as *const u16).add(1);
            let key: Vec<u16> = format!("\\StringFileInfo\\{lang:04x}{page:04x}\\FileVersion").encode_utf16().chain(Some(0)).collect();
            if !VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(key.as_ptr()), &mut ptr, &mut len).as_bool() || len == 0 {
                return None;
            }
            let s = std::slice::from_raw_parts(ptr as *const u16, len as usize);
            let v = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
            // Some files carry an empty or binary FileVersion entry (NVCVImage.dll):
            // like PowerShell, report no version rather than its bytes.
            let real = v.chars().next().is_some_and(|c| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_graphic() || c == ' ');
            real.then_some(v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DLSS NR: a Veyra install's copy is found by size, newest version
    /// first; a file that isn't NVIDIA's signed 310.8.0.0 is refused.
    #[test]
    fn dlss_nr_found_and_checked() {
        let base = std::env::temp_dir().join(format!("nvsetup-nr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(find_nr(&base), None);
        for v in ["2.2.2", "2.10.0", "1.9.0"] {
            let dir = base.join(format!(r"Programs\Veyra (NVIDIA)\versions\{v}\runtime\experimental\nr-original"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::File::create(dir.join("nvngx_dlssnr.dll")).unwrap().set_len(NR.size).unwrap();
        }
        let wrong = base.join(r"Programs\Veyra (NVIDIA)\versions\3.0.0\runtime\experimental\nr-original");
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::write(wrong.join("nvngx_dlssnr.dll"), b"too small").unwrap();
        let found = find_nr(&base).expect("found");
        assert!(found.to_string_lossy().contains(r"\2.10.0\"), "{}", found.display());
        // Right size, wrong content: refused, nothing installed.
        let root = base.join("vrv");
        let e = install_nr(&root, &found).unwrap_err();
        assert!(e.contains("isn't NVIDIA's signed DLSS NR 310.8.0.0"), "{e}");
        assert!(!nr_installed(&root));
        let _ = std::fs::remove_dir_all(base);
    }

    /// The real file, when this PC has it: installs into a temp root.
    /// Run: cargo test -p nvsetup real_dlss_nr -- --ignored  (VRV_TEST_NR=<nvngx_dlssnr.dll>)
    #[test]
    #[ignore]
    fn real_dlss_nr() {
        let src = std::env::var("VRV_TEST_NR").map(PathBuf::from).ok().or_else(|| find_nr(&PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()))).expect("a DLSS NR file");
        let root = std::env::temp_dir().join(format!("nvsetup-nr-real-{}", std::process::id()));
        install_nr(&root, &src).unwrap();
        assert!(nr_installed(&root));
        let manifest = std::fs::read_to_string(root.join(r"runtime_local\vrv-runtime-manifest.json")).unwrap();
        // NVIDIA writes this file's FileVersion with commas ("310,8,0,0").
        assert!(manifest.contains("nr-original") && (manifest.contains("310,8,0,0") || manifest.contains("310.8.0.0")), "{manifest}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// A Windows system file is validly signed; an unsigned file is rejected.
    #[test]
    fn authenticode_and_version() {
        let ntdll = Path::new(r"C:\Windows\System32\ntdll.dll");
        if ntdll.is_file() {
            let v = sign::file_version(ntdll).expect("version");
            assert!(v.chars().next().unwrap().is_ascii_digit(), "{v}");
        }
        let tmp = std::env::temp_dir().join("nvsetup-unsigned.bin");
        std::fs::write(&tmp, b"not signed").unwrap();
        assert!(sign::signer(&tmp).is_err());
        let _ = std::fs::remove_file(tmp);
    }

    /// Veyra's root rule: the nearest folder (up to 5 parents) holding runtime_local.
    #[test]
    fn app_root_rule() {
        let base = std::env::temp_dir().join(format!("nvsetup-root-{}", std::process::id()));
        let exe_dir = base.join(r"a\b\c");
        std::fs::create_dir_all(&exe_dir).unwrap();
        assert_eq!(app_root(&exe_dir), exe_dir, "none: the exe's own folder");
        std::fs::create_dir_all(base.join(r"a\runtime_local")).unwrap();
        assert_eq!(app_root(&exe_dir), base.join("a"));
        std::fs::create_dir_all(exe_dir.join("runtime_local")).unwrap();
        assert_eq!(app_root(&exe_dir), exe_dir, "the nearest one wins");
        let _ = std::fs::remove_dir_all(base);
    }

    /// Finished downloads only, newest first, any capitalisation.
    #[test]
    fn sdk_zip_in_downloads() {
        let dir = std::env::temp_dir().join(format!("nvsetup-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(find_sdk_zip(&dir), None);
        std::fs::write(dir.join("Unconfirmed 1234.crdownload"), b"x").unwrap();
        std::fs::write(dir.join("other.zip"), b"x").unwrap();
        assert_eq!(find_sdk_zip(&dir), None);
        std::fs::write(dir.join("rtx_video_sdk_v1.1.0.zip"), b"x").unwrap();
        std::fs::write(dir.join("rtx_video_sdk_v1.1.0.zip.part"), b"x").unwrap();
        assert_eq!(find_sdk_zip(&dir), None, "Firefox still writing");
        std::fs::remove_file(dir.join("rtx_video_sdk_v1.1.0.zip.part")).unwrap();
        assert_eq!(find_sdk_zip(&dir), Some(dir.join("rtx_video_sdk_v1.1.0.zip")));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("RTX_Video_SDK_v1.1.0 (1).zip"), b"x").unwrap();
        assert_eq!(find_sdk_zip(&dir), Some(dir.join("RTX_Video_SDK_v1.1.0 (1).zip")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A zip that isn't the SDK is refused with a pointer to NVIDIA's page.
    #[test]
    fn wrong_zip_refused() {
        let dir = std::env::temp_dir().join(format!("nvsetup-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rtx_video_sdk_fake.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            w.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"hello").unwrap();
            w.finish().unwrap();
        }
        let err = install_rtx_sdk(&dir.join("root"), &path, &dir.join("cache")).unwrap_err();
        assert!(err.contains(RTX_SDK_PAGE), "{err}");
        assert!(!installed(&dir.join("root"), Part::RtxSdk));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The real SDK zip, when this PC has it: installs into a temp root.
    /// Run: cargo test -p nvsetup real_sdk_zip -- --ignored  (VRV_TEST_SDK_ZIP=<zip>)
    #[test]
    #[ignore]
    fn real_sdk_zip() {
        let zip = PathBuf::from(std::env::var("VRV_TEST_SDK_ZIP").expect("VRV_TEST_SDK_ZIP"));
        let dir = std::env::temp_dir().join(format!("nvsetup-real-{}", std::process::id()));
        install_rtx_sdk(&dir.join("root"), &zip, &dir.join("cache")).expect("install");
        assert!(installed(&dir.join("root"), Part::RtxSdk));
        assert!(dir.join(r"root\runtime_local\licenses\rtx-video-sdk\NVIDIA_RTX_Video_SDK_License.pdf").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }
}
