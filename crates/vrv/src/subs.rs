//! Finds subtitle files that belong to a video, like mpv's `sub-auto=fuzzy`:
//!   - next to it, named after it:  Ep01.ass, Ep01.en.ass, Ep01.English.srt
//!   - in Subs\ / Subtitles\ (or Subs\<video name>\, as many BD releases do)
//!   - other names with the same season and episode (fansub naming), in the
//!     same folder or a Subs folder
use std::path::{Path, PathBuf};

const EXTS: [&str; 6] = ["ass", "ssa", "srt", "vtt", "sup", "sub"];
const SUB_DIRS: [&str; 4] = ["subs", "subtitles", "sub", "subtitle"];

fn is_sub(p: &Path) -> bool {
    p.extension().is_some_and(|e| EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_sub(p)).collect()).unwrap_or_default()
}

/// (season, episode) from a file name, when both can be read.
fn season_episode(stem: &str) -> Option<(u32, u32)> {
    let b = stem.to_ascii_lowercase().into_bytes();
    for i in 0..b.len() {
        if b[i] != b's' || (i > 0 && b[i - 1].is_ascii_alphabetic()) {
            continue;
        }
        // Digits starting at `from`: (value, index after them).
        let num = |from: usize| -> Option<(u32, usize)> {
            let mut j = from;
            while j < b.len() && b[j].is_ascii_digit() && j - from < 4 {
                j += 1;
            }
            if j == from {
                return None;
            }
            let n = std::str::from_utf8(&b[from..j]).ok()?.parse::<u32>().ok()?;
            Some((n, j))
        };
        if let Some((s, j)) = num(i + 1) {
            if j < b.len() && b[j] == b'e' {
                if let Some((e, _)) = num(j + 1) {
                    return Some((s, e));
                }
            }
        }
    }
    None
}

/// Subtitle files for `video`, best matches first, without duplicates.
pub fn find(video: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().into_owned())) else { return Vec::new() };
    let key = norm(&stem);
    let se = season_episode(&stem);
    let mut found: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if !found.contains(&p) {
            found.push(p);
        }
    };
    // Folders to look in: the video's own, Subs-style folders, and Subs\<video name>.
    let mut dirs = vec![dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if p.is_dir() && SUB_DIRS.contains(&name.as_str()) {
                dirs.push(p.clone());
                if let Ok(inner) = std::fs::read_dir(&p) {
                    for i in inner.flatten() {
                        if i.path().is_dir() && norm(&i.file_name().to_string_lossy()) == key {
                            dirs.push(i.path());
                        }
                    }
                }
            }
        }
    }
    for d in &dirs {
        let own_folder = d.file_name().is_some_and(|n| norm(&n.to_string_lossy()) == key);
        let mut files = files_in(d);
        files.sort();
        for f in files {
            let fstem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let named_after = norm(&fstem).starts_with(&key);
            let same_episode = se.is_some() && season_episode(&fstem) == se;
            // Inside Subs\<video name>\ every file belongs to this video.
            if own_folder || named_after || same_episode {
                add(f);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("vrv-subs-{}-{}", std::process::id(), files.len()));
        let _ = std::fs::remove_dir_all(&root);
        for f in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        root
    }

    #[test]
    fn finds_matching_subtitles() {
        let root = tree(&[
            "Show - S01E02 - Title.mkv",
            "Show - S01E02 - Title.en.ass",
            "Show - S01E02 - Title.English.srt",
            "Show - S01E03 - Other.en.ass",
            "[Fansub] Show S01E02 [ABCD].ass",
            "Subs/Show - S01E02 - Title/2_English.ass",
            "Subs/Show - S01E03 - Other/2_English.ass",
            "notes.txt",
        ]);
        let found = find(&root.join("Show - S01E02 - Title.mkv"));
        let names: Vec<String> = found.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert!(names.contains(&"Show - S01E02 - Title.en.ass".into()), "{names:?}");
        assert!(names.contains(&"Show - S01E02 - Title.English.srt".into()));
        assert!(names.contains(&"[Fansub] Show S01E02 [ABCD].ass".into()));
        assert!(names.contains(&"Subs/Show - S01E02 - Title/2_English.ass".into()));
        assert!(!names.iter().any(|n| n.contains("S01E03")), "{names:?}");
        assert_eq!(names.len(), 4);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nothing_without_matches() {
        let root = tree(&["Movie.mkv", "Other movie.srt"]);
        assert!(find(&root.join("Movie.mkv")).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
