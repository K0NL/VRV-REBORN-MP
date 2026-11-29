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

/// Environment variables after running vcvars64.bat.
pub fn env() -> Result<Vec<(String, String)>> {
    let vcvars = install_dir()?.join(r"VC\Auxiliary\Build\vcvars64.bat");
    if !vcvars.is_file() {
        return Err(format!("{} not found", vcvars.display()));
    }
    // `set` after vcvars prints the resulting environment, one NAME=value per line.
    // cmd parses its own command line: pass it verbatim (Rust's argument
    // quoting would escape the inner quotes, which cmd does not understand).
    use std::os::windows::process::CommandExt;
    let line = format!("/d /s /c \"call \"{}\" >nul && set\"", vcvars.display());
    let out = output(Command::new("cmd").raw_arg(line), "vcvars64")?;
    let vars: Vec<(String, String)> =
        out.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    if !vars.iter().any(|(k, _)| k.eq_ignore_ascii_case("VCToolsInstallDir")) {
        return Err("vcvars64.bat didn't set up the MSVC environment".into());
    }
    Ok(vars)
}

/// A command that runs inside the MSVC environment.
pub fn command(program: &str, env: &[(String, String)]) -> Command {
    let mut c = Command::new(program);
    c.env_clear();
    c.envs(env.iter().map(|(k, v)| (k, v)));
    c
}
