//! `cargo xtask deps [ffmpeg|dovi]`: Veyra's third-party libraries, built
//! exactly like Veyra's CI (.github/workflows/windows-build.yml at v2.2.3,
//! a5934c85; these pins are the same as at 52481824).
//!   ffmpeg: vcpkg @ baseline + patched FFmpeg 9.0.2 overlay, dav1d, zlib, libass
//!   dovi:   cargo-c 0.10.26 + libdovi 3.4.0 (dovi_tool @ pinned commit)
use std::process::Command;

use crate::util::{copy, mkdir, neutral_paths, run as sh};
use crate::{Args, Result};

const VCPKG_COMMIT: &str = "30ef65cad98f08e7197c9a1656fbd871bcb72f2d"; // = vcpkg.json builtin-baseline
const CARGO_C: &str = "0.10.26";

pub fn run(args: &Args) -> Result {
    let root = args.root();
    let part = args.words.first().map(String::as_str).unwrap_or("ffmpeg");
    let veyra = root.join("veyra");
    match part {
        "ffmpeg" => {
            let v = root.join("v");
            if !v.join("vcpkg.exe").is_file() {
                if !v.join(".git").exists() {
                    sh(Command::new("git").args(["init", "-q"]).arg(&v), "git init")?;
                    sh(Command::new("git").arg("-C").arg(&v).args(["remote", "add", "origin", "https://github.com/microsoft/vcpkg.git"]), "git remote")?;
                }
                sh(Command::new("git").arg("-C").arg(&v).args(["fetch", "-q", "--depth", "1", "origin", VCPKG_COMMIT]), "vcpkg fetch")?;
                sh(Command::new("git").arg("-C").arg(&v).args(["-c", "advice.detachedHead=false", "checkout", "-q", "FETCH_HEAD"]), "vcpkg checkout")?;
                use std::os::windows::process::CommandExt;
                let line = format!("/d /s /c \"\"{}\" -disableMetrics\"", v.join("bootstrap-vcpkg.bat").display());
                sh(Command::new("cmd").raw_arg(line), "vcpkg bootstrap")?;
            }
            // Veyra's own script writes the patched FFmpeg port overlay.
            let overlay = root.join("vcpkg-overlay");
            sh(
                Command::new("python").arg("-I").arg(veyra.join(r"scripts\ci\make-ffmpeg-overlay.py")).arg(&v).arg(&veyra).arg(&overlay),
                "ffmpeg overlay",
            )?;
            let cache = root.join("vcache");
            mkdir(&cache)?;
            sh(
                Command::new(v.join("vcpkg.exe"))
                    .env("VCPKG_BINARY_SOURCES", format!("clear;files,{},readwrite", cache.display()))
                    .env("VCPKG_DISABLE_METRICS", "1")
                    .args(["install", "--classic"])
                    .arg(format!("--overlay-ports={}", overlay.display()))
                    .args(["--clean-after-build", "ffmpeg[core,avcodec,avformat,avfilter,swresample,swscale,dav1d,zlib]:x64-windows", "libass:x64-windows-static"]),
                "vcpkg install",
            )?;
            let _ = Command::new(v.join("vcpkg.exe")).args(["list", "--classic"]).status();
        }
        "dovi" => {
            let has_cinstall = Command::new("cargo").args(["cinstall", "--version"]).output().map(|o| o.status.success()).unwrap_or(false);
            if !has_cinstall {
                sh(Command::new("cargo").args(["install", "cargo-c", "--version", CARGO_C, "--locked"]), "cargo-c install")?;
            }
            let prefix = root.join("dovi");
            sh(
                Command::new("cargo")
                    .current_dir(root.join(r"sdk-src\dovi_tool\dolby_vision"))
                    .env("CARGO_ENCODED_RUSTFLAGS", neutral_paths(&root.join("sdk-src"), "src"))
                    .args(["cinstall", "--release", "--locked", "--prefix"])
                    .arg(&prefix)
                    .args(["--library-type", "cdylib"]),
                "libdovi build",
            )?;
            // find_library() looks for dovi.lib; cargo-c names the MSVC import library dovi.dll.lib.
            let (lib, dll_lib) = (prefix.join(r"lib\dovi.lib"), prefix.join(r"lib\dovi.dll.lib"));
            if !lib.is_file() && dll_lib.is_file() {
                copy(&dll_lib, &lib)?;
            }
            if !prefix.join(r"include\libdovi\rpu_parser.h").is_file() {
                return Err("libdovi header missing".into());
            }
        }
        other => return Err(format!("unknown part `{other}` (ffmpeg or dovi)")),
    }
    eprintln!("DONE {part}");
    Ok(())
}
