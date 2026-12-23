//! The test version: VRV in a folder of its own beside the installed one. A
//! build with the feature `trial` becomes one through a file called
//! `test-version.txt` beside it. It keeps everything in `data` there and
//! begins with a copy of your library, settings, covers and plugins. The
//! installed VRV, its media server and its torrents aren't touched or used.
#![cfg(feature = "trial")]
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

/// The test version's data folder; None in every other VRV.
pub fn folder() -> Option<&'static Path> {
    static IT: OnceLock<Option<PathBuf>> = OnceLock::new();
    IT.get_or_init(|| {
        let here = std::env::current_exe().ok()?.parent()?.to_path_buf();
        if !here.join("test-version.txt").is_file() {
            return None;
        }
        let data = here.join("data");
        if !data.join("library.json").exists() {
            if let Some(a) = std::env::var_os("APPDATA") {
                let _ = first_start(&PathBuf::from(a).join("VRV-REBORN"), &data);
            }
        }
        Some(data)
    })
    .as_deref()
}

/// Copies what belongs to the library from `from`, which is only read. The
/// media server stays off here: the installed one runs already, on the same
/// port. Torrents and the renaming tool's undo list aren't taken along.
fn first_start(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let read = |name: &str| std::fs::read(from.join(name)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).filter(Value::is_object);
    let mut all = read("library.json").or_else(|| read("library.last-good.json")).unwrap_or_else(|| json!({}));
    let mut set = |part: &str, name: &str, v: Value| {
        if !all[part].is_object() {
            all[part] = json!({});
        }
        all[part][name] = v;
    };
    set("server", "on", json!(false));
    set("updates", "check_at_start", json!(false));
    if let Some(m) = read("metadata.json").or_else(|| read("metadata.last-good.json")) {
        std::fs::write(to.join("metadata.json"), m.to_string())?;
    }
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if name == "meta" || name == "plugins" {
            copy_all(&e.path(), &to.join(e.file_name()))?;
        } else if name.starts_with("background") && e.path().is_file() {
            std::fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    // Last: with it there, the next start takes this copy as it is.
    std::fs::write(to.join("library.json"), all.to_string())
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let there = to.join(e.file_name());
        if e.path().is_dir() {
            copy_all(&e.path(), &there)?;
        } else {
            std::fs::copy(e.path(), there)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_it_begins_with() {
        let dir = std::env::temp_dir().join(format!("vrv-trial-{}", std::process::id()));
        let (from, to) = (dir.join("VRV-REBORN"), dir.join("data"));
        for d in ["meta", r"plugins\more", "torrents", "server"] {
            std::fs::create_dir_all(from.join(d)).unwrap();
        }
        let put = |n: &str, t: &str| std::fs::write(from.join(n), t).unwrap();
        put("library.json", r#"{"folders":["X:\\tv"],"server":{"on":true,"keep":true},"playback":{"variable_refresh":true},"progress":{"X:\\tv\\a.mkv":{"pos":3.0}}}"#);
        put("metadata.json", r#"{"enabled":true,"shows":{}}"#);
        put(r"meta\1.jpg", "cover");
        put(r"plugins\more\a.toml", "a");
        put(r"torrents\session.json", "{}");
        put(r"server\config.json", "{}");
        put("renames.json", "[]");
        put("background.jpg", "mine");
        let before = std::fs::read(from.join("library.json")).unwrap();
        first_start(&from, &to).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(to.join("library.json")).unwrap()).unwrap();
        assert_eq!((&v["server"]["on"], &v["server"]["keep"], &v["playback"]["variable_refresh"]), (&json!(false), &json!(true), &json!(true)));
        assert_eq!((&v["folders"][0], &v["progress"][r"X:\tv\a.mkv"]["pos"]), (&json!(r"X:\tv"), &json!(3.0)));
        for (n, there) in [(r"meta\1.jpg", true), (r"plugins\more\a.toml", true), ("background.jpg", true), ("metadata.json", true), ("torrents", false), ("server", false), ("renames.json", false)] {
            assert_eq!(to.join(n).exists(), there, "{n}");
        }
        assert_eq!(std::fs::read(from.join("library.json")).unwrap(), before);
        // Nothing to copy: it begins empty, and still without the server.
        first_start(&dir.join("nowhere"), &dir.join("empty")).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(r"empty\library.json")).unwrap()).unwrap();
        assert_eq!(v["server"]["on"], json!(false));
        let _ = std::fs::remove_dir_all(dir);
    }
}
