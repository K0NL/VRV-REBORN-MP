//! The Visual Studio x64 build environment (vcvars64.bat), captured once and
//! applied to the commands that need it, instead of wrapping every step in cmd.
use std::path::PathBuf;
use std::process::Command;

use crate::Result;
use crate::util::output;

fn vswhere() -> PathBuf {
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    PathBuf::from(pf86).join(r"Microsoft Visual Studio\Installer\vswhere.exe")
}

/// The latest Visual Studio installation folder.
pub fn install_dir() -> Result<PathBuf> {
    let out = output(Command::new(vswhere()).args(["-latest", "-products", "*", "-property", "installationPath"]), "vswhere")?;
    let dir = out.lines().next().unwrap_or("").trim();
    if dir.is_empty() { Err("Visual Studio not found (vswhere)".into()) } else { Ok(PathBuf::from(dir)) }
}
