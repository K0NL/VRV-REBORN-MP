//! Links veyra_capi.lib and copies the runtime DLLs (bridge, FFmpeg, libdovi)
//! next to the build outputs so binaries and tests start without PATH tweaks.
//!
//! Env overrides:
//!   VEYRA_CAPI_DIR   folder with veyra_capi.dll/.lib (default C:\anime-build\b\vrv_capi)
//!   VEYRA_DEPS_BINS  ';'-separated folders whose *.dll are staged too
//!                    (default: vcpkg FFmpeg bin + libdovi bin under C:\anime-build)
use std::path::{Path, PathBuf};

fn main() {
    let capi = std::env::var("VEYRA_CAPI_DIR").unwrap_or_else(|_| r"C:\anime-build\b\vrv_capi".into());
    let capi = PathBuf::from(capi);
    println!("cargo:rerun-if-env-changed=VEYRA_CAPI_DIR");
    println!("cargo:rerun-if-env-changed=VEYRA_DEPS_BINS");
    println!("cargo:rerun-if-changed={}", capi.join("veyra_capi.dll").display());
    if !capi.join("veyra_capi.lib").is_file() {
        panic!(
            "veyra_capi.lib not found in {} — build it with `cargo xtask engine --targets veyra_capi`",
            capi.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", capi.display());
    println!("cargo:rustc-link-lib=dylib=veyra_capi");

    let deps = std::env::var("VEYRA_DEPS_BINS").unwrap_or_else(|_| {
        r"C:\anime-build\v\installed\x64-windows\bin;C:\anime-build\dovi\bin".into()
    });
    let mut dirs: Vec<PathBuf> = vec![capi.clone()];
    dirs.extend(deps.split(';').filter(|s| !s.is_empty()).map(PathBuf::from));

    // OUT_DIR is target/<profile>/build/<pkg>[-hash]/[hash/]out depending on
    // cargo's build-dir layout: the profile dir is the parent of "build".
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let profile = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .expect("target profile dir")
        .to_path_buf();
    // veyra-runtime/ is what .cargo/runner.ps1 puts on PATH for tests and runs;
    // the profile dir copy serves binaries started directly.
    for dest in [profile.join("veyra-runtime"), profile.clone()] {
        let _ = std::fs::create_dir_all(&dest);
        for dir in &dirs {
            stage(dir, &dest);
        }
    }

    // Veyra finds shaders and NVIDIA runtimes relative to the running .exe
    // (app root = first ancestor holding runtime_local/). Junction both into
    // the profile dir so tests and `cargo run` binaries find them; nothing is
    // copied. Overrides: VEYRA_RUNTIME_LOCAL, VEYRA_SHADERS.
    println!("cargo:rerun-if-env-changed=VEYRA_RUNTIME_LOCAL");
    println!("cargo:rerun-if-env-changed=VEYRA_SHADERS");
    let runtime_local = std::env::var("VEYRA_RUNTIME_LOCAL").unwrap_or_else(|_| r"C:\anime-build\runtime_local".into());
    let shaders = std::env::var("VEYRA_SHADERS").unwrap_or_else(|_| r"C:\anime-build\b\shaders".into());
    junction(&profile.join("runtime_local"), Path::new(&runtime_local));
    junction(&profile.join("shaders"), Path::new(&shaders));
}

fn junction(link: &Path, target: &Path) {
    if link.exists() || !target.is_dir() {
        return;
    }
    // mklink /J needs no admin rights (unlike a directory symlink).
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status();
    if !status.is_ok_and(|s| s.success()) {
        println!("cargo:warning=could not create junction {} -> {}", link.display(), target.display());
    }
}

fn stage(from: &Path, to: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
            // One that was built anew is copied again.
            println!("cargo:rerun-if-changed={}", p.display());
            let target = to.join(p.file_name().unwrap());
            let newer = match (p.metadata().and_then(|m| m.modified()), target.metadata().and_then(|m| m.modified())) {
                (Ok(a), Ok(b)) => a > b,
                _ => true,
            };
            if newer && std::fs::copy(&p, &target).is_err() {
                // A running (or stuck) program keeps its DLLs locked, but a
                // locked file can still be renamed: move it aside and retry.
                let aside = target.with_extension(format!("dll.old-{}", std::process::id()));
                let ok = std::fs::rename(&target, &aside).is_ok() && std::fs::copy(&p, &target).is_ok();
                if !ok {
                    println!("cargo:warning=could not update {} (in use?) - it is stale", target.display());
                }
            }
        }
    }
}
