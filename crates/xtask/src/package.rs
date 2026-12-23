//! `cargo xtask package [--installer] [--public]`: builds a self-contained app
//! folder and (with --installer) the Inno Setup installer.
//!
//! Output (outside OneDrive), --out overrides:
//!   C:\anime-build\dist\VRV REBORN MP\           the portable app folder
//!   C:\anime-build\dist\VRV-REBORN-MP-Setup.exe  with --installer
//!
//! --version V: the installer's version (default: today's date, yyyy.mm.dd).
//! --public: the build to share (C:\anime-build\dist\public\...). It carries no
//! NVIDIA files: NVIDIA licenses them separately, and the app's Settings →
//! NVIDIA features downloads them from NVIDIA.
//!
//! VRV is one program: its engine, interface and shaders are in the exe. What
//! lies beside it: Microsoft's C++ runtime, `runtime_local` for NVIDIA's files,
//! the media server and its RTX program, and the licences.
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{app_dir, copy, copy_tree, mkdir, neutral_paths, run as run_cmd, today};
use crate::{Args, Result, msvc};

/// The key in tmdb-key.txt: its first line with text, without the spaces and
/// quotes around it (or a byte-order mark).
fn tmdb_key(text: &str) -> Option<&str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.trim().trim_matches(|c| c == '"' || c == '\'').trim())
        .find(|l| !l.is_empty())
}

/// The key as the exe gets it: "x1:" and hex, its bytes mixed with a mask
/// (vrv's tmdb::unmask undoes it), so the exe doesn't hold it as plain text.
/// Not a secret: anyone who looks can still find it.
fn mask(key: &str) -> String {
    const MASK: &[u8] = b"VRV REBORN MP / TMDB";
    let hex: String = key.bytes().zip(MASK.iter().cycle()).map(|(b, m)| format!("{:02x}", b ^ m)).collect();
    format!("x1:{hex}")
}

/// A running VRV locks its exe; a locked file can still be renamed aside.
fn move_aside_if_locked(exe: &Path) {
    if exe.is_file() && std::fs::OpenOptions::new().write(true).open(exe).is_err() {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let aside = exe.with_file_name(format!("vrv-reborn.inuse-{secs}.exe"));
        if std::fs::rename(exe, &aside).is_ok() {
            eprintln!("{} is in use; moved it aside to {}", exe.display(), aside.display());
        }
    }
}

pub fn run(args: &Args) -> Result {
    let app = app_dir();
    let root = args.root();
    let public = args.flag("public");
    let out = args.value("out").map(PathBuf::from).unwrap_or_else(|| if public { root.join(r"dist\public") } else { root.join("dist") });
    let rel = app.join(r"target\release");
    let stage = out.join("VRV REBORN MP");

    // 1. Fresh release build.
    move_aside_if_locked(&rel.join("vrv-reborn.exe"));
    // --version also goes into the exe (VRV_VERSION): Settings > Updates
    // compares it with GitHub's latest release.
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build.current_dir(&app).args(["build", "-p", "vrv", "-p", "enhance", "--release"]);
    if args.flag("trial") {
        build.args(["--features", "vrv/trial"]);
    }
    build.env("CARGO_ENCODED_RUSTFLAGS", neutral_paths(&app, "vrv"));
    match args.value("version") {
        Some(v) => build.env("VRV_VERSION", v),
        None => build.env_remove("VRV_VERSION"),
    };
    // TMDB's key for Discover's Films and TV (VRV_TMDB_KEY): <root>\tmdb-key.txt,
    // outside the repository, so it's never committed. Never printed.
    let key_file = root.join("tmdb-key.txt");
    match std::fs::read_to_string(&key_file).ok().as_deref().and_then(tmdb_key) {
        Some(k) => {
            build.env("VRV_TMDB_KEY", mask(k));
            eprintln!("TMDB key: from {}", key_file.display());
        }
        None => {
            build.env_remove("VRV_TMDB_KEY");
            eprintln!("TMDB key: none ({} not found or empty); Films and TV will need a key of the user's own", key_file.display());
        }
    }
    run_cmd(&mut build, "cargo build")?;

    if stage.exists() {
        std::fs::remove_dir_all(&stage).map_err(|e| format!("clear {}: {e}", stage.display()))?;
    }
    mkdir(&stage)?;

    // 2. The programs.
    copy(&rel.join("vrv-reborn.exe"), &stage.join("vrv-reborn.exe"))?;
    // Enhanced streams for VRV Server: beside the app, whose NVIDIA files it
    // uses. The server is in server\ and looks here.
    copy(&rel.join("vrv-enhance.exe"), &stage.join("vrv-enhance.exe"))?;
    // VRV Server, a program of its own that isn't in this repository:
    // --server <its folder>, as its own release tool makes it.
    match args.value("server").map(PathBuf::from) {
        Some(from) => {
            for needed in ["VRV Server.exe", "ffmpeg.exe", "ffprobe.exe", r"licenses\VRV-Server.txt", r"licenses\THIRD-PARTY.txt", r"licenses\FFmpeg.txt"] {
                if !from.join(needed).is_file() {
                    return Err(format!("{} is missing: the server isn't packed without it", from.join(needed).display()));
                }
            }
            copy_tree(&from, &stage.join("server"), &["*.pdb"])?;
        }
        None => eprintln!("without the media server (--server <its folder> puts it in)"),
    }

    // 3. Microsoft's C++ runtime, beside the exe as Microsoft allows: not every
    //    PC has it. NVIDIA's part of the engine is C++, the rest needs little.
    let redist = msvc::install_dir()?.join(r"VC\Redist\MSVC");
    let mut crts: Vec<PathBuf> = std::fs::read_dir(&redist)
        .map_err(|e| format!("{}: {e}", redist.display()))?
        .flatten()
        .filter_map(|v| std::fs::read_dir(v.path().join("x64")).ok())
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| p.is_dir() && p.file_name().is_some_and(|n| crate::util::wildcard("Microsoft.VC14*.CRT", &n.to_string_lossy())))
        .collect();
    crts.sort();
    let crt = crts.pop().ok_or("Visual C++ x64 CRT redist folder not found")?;
    for dll in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
        copy(&crt.join(dll), &stage.join(dll))?;
    }

    // 4. NVIDIA's files (real copies, not the dev junctions). The public build
    //    has none: the app downloads them from NVIDIA.
    if public {
        mkdir(&stage.join("runtime_local"))?;
        std::fs::write(
            stage.join(r"runtime_local\README.txt"),
            "NVIDIA's components (DLSS, NVIDIA Video Effects, RTX Video SDK) go here.\r\n\
             VRV installs them: Settings > NVIDIA features > Set up NVIDIA features.\r\n\
             See SETUP.txt next to vrv-reborn.exe.\r\n",
        )
        .map_err(|e| e.to_string())?;
    } else {
        copy_tree(&root.join("runtime_local"), &stage.join("runtime_local"), &[])?;
    }

    // 5. Licences and notices.
    let lic = stage.join("licenses");
    mkdir(&lic)?;
    // VRV's own, and every library in its programs with its licence's text.
    copy(&app.join("LICENSE"), &lic.join("VRV.txt"))?;
    let others = crate::notices::text(&app, &["vrv", "enhance"])?;
    std::fs::write(lic.join("THIRD-PARTY.txt"), others.replace('\n', "\r\n")).map_err(|e| e.to_string())?;
    if let Some(dlss) = std::fs::read_dir(root.join(r"sdk-src\DLSS")).ok().and_then(|d| {
        d.flatten().map(|e| e.path()).find(|p| p.is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("LICENSE")))
    }) && !public
    {
        copy(&dlss, &lic.join("NVIDIA-DLSS-LICENSE.txt"))?;
    }
    copy(&app.join(r"third_party\README.md"), &lic.join("rqbit-VRV-changes.md"))?;
    if app.join("SETUP.txt").is_file() {
        copy(&app.join("SETUP.txt"), &stage.join("SETUP.txt"))?;
    }
    let readme = if public {
        format!(
            "VRV (REBORN MP) {}\r\n\r\n\
             Needs: Windows 10 or 11, 64 bits. For NVIDIA's effects (RTX Video, DLSS,\r\n\
             frame generation) a GeForce RTX card with a current driver; without one\r\n\
             VRV is a plain player. Built and tested on an RTX 5070.\r\n\r\n\
             NVIDIA's own components (DLSS, NVIDIA Video Effects, RTX Video SDK) are not\r\n\
             included: NVIDIA licenses them separately. Set them up in the app:\r\n\
             Settings > NVIDIA features > Set up NVIDIA features (see SETUP.txt).\r\n\r\n\
             Your library, settings and logs live in %APPDATA%\\VRV-REBORN (per user).\r\n\r\n\
             VRV's page, with its source to read: https://github.com/K0NL/VRV-REBORN-MP\r\n\
             Video engine: VRV's own. Interface: made with Slint (slint.dev). VRV's\r\n\
             licence and those of everything in it: licenses\\.\r\n\
             {}Unofficial personal project; not affiliated with Crunchyroll or NVIDIA.\r\n",
            today(),
            if args.value("server").is_some() {
                "The media server (server\\VRV Server.exe, Settings > Media server) is a program\r\n\
                 of its own with a licence of its own: server\\licenses\\VRV-Server.txt. FFmpeg\r\n\
                 (LGPL) is beside it: server\\licenses\\FFmpeg.txt.\r\n"
            } else {
                ""
            }
        )
    } else {
        format!(
        "VRV (REBORN MP) - personal build {}\r\n\r\n\
         Needs: Windows 10/11 x64, an NVIDIA RTX GPU with a current driver for the\r\n\
         NVIDIA effects (DLSS, RTX Video SR/HDR, VFG frame generation).\r\n\r\n\
         Your library, settings and logs live in %APPDATA%\\VRV-REBORN (per user).\r\n\r\n\
         Video engine: VRV's own. Interface: made with Slint (slint.dev). NVIDIA DLSS,\r\n\
         RTX Video SDK and Video Effects (nvidia-vfx)\r\n\
         runtimes are under NVIDIA's licences (see licenses\\ and runtime_local\\licenses\\).\r\n\
         Personal use: don't redistribute this package.\r\n",
            today()
        )
    };
    std::fs::write(stage.join("README.txt"), readme).map_err(|e| e.to_string())?;

    let (files, bytes) = count(&stage);
    eprintln!("staged {files} files, {} MB -> {}", bytes / (1024 * 1024), stage.display());

    // 6. Installer.
    if args.flag("installer") {
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();
        let pf = std::env::var("ProgramFiles").unwrap_or_default();
        let iscc = [format!(r"{local}\Programs\Inno Setup 6\ISCC.exe"), format!(r"{pf86}\Inno Setup 6\ISCC.exe"), format!(r"{pf}\Inno Setup 6\ISCC.exe")]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
            .ok_or("Inno Setup 6 (ISCC.exe) not found")?;
        let mut iscc_cmd = Command::new(iscc);
        // --version 2026.11.29.2: a second release on the same day still upgrades the first.
        if let Some(v) = args.value("version") {
            iscc_cmd.arg(format!("/DAppVersion={v}"));
        }
        run_cmd(
            iscc_cmd
                .arg("/Q")
                .arg(format!("/DStage={}", stage.display()))
                .arg(format!("/DOutDir={}", out.display()))
                .arg(format!("/DIconFile={}", app.join(r"ui\brand\vrv.ico").display()))
                .arg(app.join(r"packaging\vrv.iss")),
            "ISCC",
        )?;
        let setup = out.join("VRV-REBORN-MP-Setup.exe");
        let size = std::fs::metadata(&setup).map(|m| m.len()).unwrap_or(0);
        eprintln!("installer: {} ({} MB)", setup.display(), size / (1024 * 1024));
    }
    Ok(())
}

fn count(dir: &Path) -> (u64, u64) {
    let mut acc = (0, 0);
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                let (f, b) = count(&p);
                acc.0 += f;
                acc.1 += b;
            } else {
                acc.0 += 1;
                acc.1 += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    acc
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tmdb_key_is_read_and_masked() {
        assert_eq!(super::tmdb_key("\u{feff}\n  \"abc\" \r\nother\n"), Some("abc"));
        assert_eq!(super::tmdb_key(" \n\n"), None);
        // The same as vrv's test (tmdb.rs: keys).
        assert_eq!(super::mask("abc"), "x1:373035");
    }
}
