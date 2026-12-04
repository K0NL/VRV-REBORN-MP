//! 0. Compiles the Slint UI.
//! 1. Embeds vrv.manifest (Windows 8.1/10+ compatibility). Veyra's subtitle
//!    overlay is a layered child window, which Windows only allows for
//!    programs that declare Windows 8+ support.
//! 2. Embeds ui/brand/vrv.ico as the exe's icon resource (Explorer, shortcuts,
//!    pinned taskbar entries). Compiled with the Windows SDK's rc.exe.
//! 3. Reserves an 8 MiB default thread stack (see below).
use std::path::{Path, PathBuf};

fn main() {
    // 0. The Slint UI (ui/*.slint), compiled into the exe.
    slint_build::compile("ui/app.slint").expect("compile ui/app.slint");
    // The release version (cargo xtask package --version) for Settings > Updates.
    println!("cargo:rerun-if-env-changed=VRV_VERSION");

    // 3. Veyra 2.2.3's playback thread is a plain std::thread, so it gets the
    //    exe's default stack, and EngineController::run alone takes 0xE2470
    //    bytes (905 KiB, read from its __chkstk call): the 1 MiB default
    //    overflows when a file opens. Veyra links its own app with 8 MiB.
    println!("cargo:rustc-link-arg-bins=/STACK:8388608");

    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = crate_dir.join("vrv.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());

    let ico = crate_dir.join("../../ui/brand/vrv.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let ico = std::fs::canonicalize(&ico).expect("ui/brand/vrv.ico (run `cargo xtask icon`)");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("vrv.rc");
    let res = out.join("vrv.res");
    let ico_path = ico.display().to_string().trim_start_matches(r"\\?\").replace('\\', "\\\\");
    std::fs::write(&rc, format!("1 ICON \"{ico_path}\"\n")).unwrap();
    let rc_exe = find_rc().expect("rc.exe from the Windows 10/11 SDK");
    let status = std::process::Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg(&rc)
        .status()
        .expect("run rc.exe");
    assert!(status.success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

/// Newest x64 rc.exe under the Windows Kits.
fn find_rc() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into()))
        .join(r"Windows Kits\10\bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .map(|e| e.path().join(r"x64\rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}
