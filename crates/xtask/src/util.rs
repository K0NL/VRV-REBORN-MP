//! Shared helpers: project paths, running tools, copying folders.
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::Result;

/// anime-app\ (the workspace root).
pub fn app_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().map(strip_verbatim).unwrap_or_else(|_| PathBuf::from(".."))
}

/// `\\?\C:\x` -> `C:\x` (tools such as cmd and CMake don't take verbatim paths).
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(s) => PathBuf::from(s),
        None => p,
    }
}

/// Runs a command, echoing it first; fails with `what` on a non-zero exit.
pub fn run(cmd: &mut Command, what: &str) -> Result {
    eprintln!("> {cmd:?}");
    let status = cmd.status().map_err(|e| format!("{what}: couldn't start ({e})"))?;
    if status.success() { Ok(()) } else { Err(format!("{what} failed ({status})")) }
}

/// Compiler flags that keep this PC's folders, and with them its user's name,
/// out of the programs: without them, messages about errors name the source
/// files by their full paths. The last prefix that fits is the one used.
pub fn neutral_paths(source: &Path, name: &str) -> String {
    let home = |of: &str, or: &str| std::env::var_os(of).map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(|p| Path::new(&p).join(or)));
    let mut flags = Vec::new();
    let mut put = |from: Option<PathBuf>, to: &str| flags.extend(from.map(|f| format!("--remap-path-prefix={}={to}", f.display())));
    put(std::env::var_os("USERPROFILE").map(PathBuf::from), "home");
    put(home("CARGO_HOME", ".cargo").map(|p| p.join("registry").join("src")), "crates");
    put(home("RUSTUP_HOME", ".rustup").map(|p| p.join("toolchains")), "rust");
    put(Some(source.to_path_buf()), name);
    // VRV's engine lies beside the app.
    put(source.parent().map(|p| p.join("vrv-engine")), "vrv-engine");
    // What cargo separates flags with, so a path may have spaces.
    flags.join("\u{1f}")
}

/// Runs a command and returns its standard output.
pub fn output(cmd: &mut Command, what: &str) -> Result<String> {
    let out = cmd.output().map_err(|e| format!("{what}: couldn't start ({e})"))?;
    if !out.status.success() {
        return Err(format!("{what} failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn mkdir(p: &Path) -> Result {
    std::fs::create_dir_all(p).map_err(|e| format!("create {}: {e}", p.display()))
}

pub fn copy(from: &Path, to: &Path) -> Result {
    if let Some(parent) = to.parent() {
        mkdir(parent)?;
    }
    std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()))
}

/// Copies every file under `from` to `to`, skipping file names matching any
/// of `skip` (simple `*` patterns). Follows junctions like Copy-Item did.
pub fn copy_tree(from: &Path, to: &Path, skip: &[&str]) -> Result<usize> {
    let mut n = 0;
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            n += copy_tree(&path, &to.join(&name), skip)?;
        } else if !skip.iter().any(|p| wildcard(p, &name)) {
            copy(&path, &to.join(&name))?;
            n += 1;
        }
    }
    Ok(n)
}

/// `*`-only glob match, case-insensitive (Windows file names).
pub fn wildcard(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.to_ascii_lowercase(), name.to_ascii_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == n;
    }
    let mut rest = n.as_str();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
    }
    true
}

/// Today's date as YYYY-MM-DD (local time is not needed for a build stamp).
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard("*.pdb", "Foo.PDB"));
        assert!(wildcard("make_icon.py", "make_icon.py"));
        assert!(!wildcard("*.rgba", "icon.png"));
        assert!(wildcard("vrv-reborn.inuse-*.exe", "vrv-reborn.inuse-123.exe"));
    }
}
