//! `cargo xtask engine`: configure + build Veyra's engine library (no Qt UI)
//! and our veyra_capi bridge, in the MSVC x64 environment. Mirrors Veyra CI's
//! configure step, CUDA driver headers included: without cuda.h native VFG
//! and VFX SR compile out. Veyra's CI takes them from NVIDIA's
//! nvidia-cuda-runtime-cu12 wheel since 2.2.3; we use the copy in the Optical
//! Flow SDK that fetch-sdks.ps1 already checks out.
//!
//!   --targets a,b     CMake targets (default veyra_engine; the bridge is veyra_capi)
//!   --reconfigure     run the CMake configure step again
//!   --shaders         also build every veyra_shader_* target, as Veyra CI does
use std::path::Path;

use crate::util::{app_dir, run as sh};
use crate::{Args, Result, msvc};

const HOOK_MARKER: &str = "# VRV (REBORN) capi hook";

/// Our only change to the Veyra fork: a hook that adds the VRV bridge as a
/// subdirectory when VRV_CAPI_DIR is set. Appended once; returns true if added.
fn ensure_capi_hook(cmakelists: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(cmakelists).map_err(|e| format!("{}: {e}", cmakelists.display()))?;
    if text.contains(HOOK_MARKER) {
        return Ok(false);
    }
    let hook = format!("\n{HOOK_MARKER}\nif(VRV_CAPI_DIR AND TARGET veyra_engine)\n  add_subdirectory(\"${{VRV_CAPI_DIR}}\" vrv_capi)\nendif()\n");
    std::fs::write(cmakelists, text + &hook).map_err(|e| format!("{}: {e}", cmakelists.display()))?;
    Ok(true)
}

pub fn run(args: &Args) -> Result {
    let root = args.root();
    let (src, bin) = (root.join("veyra"), root.join("b"));
    let targets: Vec<String> = args.value("targets").unwrap_or_else(|| "veyra_engine".into()).split(',').filter(|s| !s.is_empty()).map(String::from).collect();
    let capi = app_dir().join(r"engine\capi");
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");

    let mut reconfigure = args.flag("reconfigure") | ensure_capi_hook(&src.join("CMakeLists.txt"))?;
    let cache = std::fs::read_to_string(bin.join("CMakeCache.txt")).unwrap_or_default();
    if !cache.contains("VRV_CAPI_DIR:") {
        reconfigure = true;
    }
    let env = msvc::env()?;
    if reconfigure {
        let r = fwd(&root);
        sh(
            msvc::command("cmake", &env).current_dir(&src).args([
                "--preset".to_string(),
                "x64-release".into(),
                "-B".into(),
                fwd(&bin),
                "-DVEYRA_ENABLE_EXPERIMENTAL_DLSSNR=ON".into(),
                format!("-DVEYRA_DLSS_SDK_ROOT={}/third_party_local/nvidia/DLSS_SDK_310.9.16", fwd(&src)),
                format!("-DVEYRA_FFMPEG_ROOT={r}/v/installed/x64-windows"),
                format!("-DVEYRA_LIBASS_ROOT={r}/v/installed/x64-windows-static"),
                format!("-DVEYRA_LIBDOVI_ROOT={r}/dovi"),
                format!("-DVEYRA_CUDA_DRIVER_INCLUDE_DIR={r}/sdk-src/Optical-Flow-SDK/NvOFFRUC/NvOFFRUCSample/cudart_header"),
                format!("-DVRV_CAPI_DIR={}", fwd(&capi)),
            ]),
            "cmake configure",
        )?;
    }
    sh(
        msvc::command("cmake", &env).current_dir(&src).arg("--build").arg(&bin).arg("--parallel").arg("--target").args(&targets),
        "cmake build",
    )?;
    if args.flag("shaders") {
        // Every veyra_shader_* target, as Veyra CI does after the main build.
        let list = crate::util::output(msvc::command("ninja", &env).arg("-C").arg(&bin).args(["-t", "targets", "all"]), "ninja targets")?;
        let shaders: Vec<&str> = list.lines().filter_map(|l| l.split(':').next()).filter(|t| t.starts_with("veyra_shader_")).collect();
        let mut failed = Vec::new();
        for t in &shaders {
            let ok = msvc::command("cmake", &env).arg("--build").arg(&bin).args(["--target", t]).output().map(|o| o.status.success()).unwrap_or(false);
            if !ok {
                failed.push(*t);
            }
        }
        eprintln!("shaders: {} built, {} failed {failed:?}", shaders.len() - failed.len(), failed.len());
        if !failed.is_empty() {
            return Err(format!("shader targets failed: {failed:?}"));
        }
    }
    eprintln!("DONE engine");
    Ok(())
}
