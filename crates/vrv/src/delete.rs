//! What deleting a show takes: its folder with everything in it, or only its
//! own files where something else lies in there, too. This only finds out;
//! nothing is deleted here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::library::{VIDEO_EXT, same_path};
use crate::series::{is_generic, series_name, tokens};

/// A folder with more in it than this isn't one show's.
const MOST: usize = 50_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Folders and single files with their sizes, none inside another.
    pub paths: Vec<(PathBuf, u64)>,
    pub videos: usize,
    /// What goes along: subtitles, pictures, whatever lies in those folders.
    pub others: usize,
    /// What those are, the most frequent first: "ass", "jpg".
    pub kinds: Vec<String>,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.paths.iter().map(|p| p.1).sum()
    }
}

fn is_video(p: &Path) -> bool {
    p.extension().is_some_and(|x| VIDEO_EXT.contains(&x.to_string_lossy().to_lowercase().as_str()))
}

fn norm(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Every file under `dir` with its size. None when that can't be said for
/// sure: something in it can't be read, or leads elsewhere.
fn files(dir: &Path) -> Option<Vec<(PathBuf, u64)>> {
    let (mut out, mut next) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(&d).ok()? {
            let e = e.ok()?;
            let kind = e.file_type().ok()?;
            if kind.is_symlink() || out.len() > MOST {
                return None;
            }
            if kind.is_dir() { next.push(e.path()) } else { out.push((e.path(), e.metadata().ok()?.len())) }
        }
    }
    Some(out)
}

/// `videos`: the files of the show, or of one of its seasons. `folders`: the
/// folders they're in. `roots`: the library's folders, which always stay.
pub fn plan(videos: &[String], folders: &[String], roots: &[String]) -> Plan {
    let mine: HashSet<String> = videos.iter().map(|v| norm(Path::new(v))).collect();
    let roots: Vec<String> = roots.iter().map(|r| norm(Path::new(r))).collect();
    // Inside a library folder, and none of them in it.
    let may = |p: &Path| {
        let p = norm(p);
        roots.iter().any(|r| p.starts_with(&format!("{r}\\"))) && !roots.iter().any(|r| *r == p || r.starts_with(&format!("{p}\\")))
    };
    // Every video in it is one of these. (Empty ones are placeholders.)
    let only_these = |dir: &Path| files(dir).is_some_and(|all| all.iter().all(|(f, len)| *len == 0 || !is_video(f) || mine.contains(&norm(f))));
    // "Show\Season 2", "Show\Show S02": the folder above is the show's own.
    let part_of = |dir: &Path, up: &Path| {
        let (a, b) = (tokens(&series_name(&name(dir))), tokens(&series_name(&name(up))));
        !is_generic(&name(up)) && !b.is_empty() && (is_generic(&name(dir)) || !a.is_empty() && (a.starts_with(&b) || b.starts_with(&a)))
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for f in folders {
        let mut dir = PathBuf::from(f);
        if may(&dir) && only_these(&dir) {
            while let Some(up) = dir.parent().filter(|up| may(up) && part_of(&dir, up) && only_these(up)) {
                dir = up.to_path_buf();
            }
            paths.push(dir);
            continue;
        }
        // Its own files, and what's named after them.
        let own: Vec<&Path> = videos.iter().map(Path::new).filter(|v| v.parent().is_some_and(|p| same_path(&p.to_string_lossy(), f))).collect();
        let stems: Vec<String> = own.iter().filter_map(|v| v.file_stem()).map(|s| format!("{}.", s.to_string_lossy().to_lowercase())).collect();
        paths.extend(own.iter().map(|v| v.to_path_buf()));
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().to_lowercase());
            if !is_video(&p) && e.file_type().is_ok_and(|t| t.is_file()) && stems.iter().any(|s| n.starts_with(s.as_str())) {
                paths.push(p);
            }
        }
    }
    paths.sort_by_key(|p| norm(p));
    paths.dedup_by_key(|p| norm(p));
    let all: Vec<String> = paths.iter().map(|p| norm(p)).collect();
    let mut out = Plan::default();
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for (p, n) in paths.into_iter().zip(&all) {
        if all.iter().any(|o| n.starts_with(&format!("{o}\\"))) {
            continue;
        }
        let in_it = match std::fs::metadata(&p) {
            Ok(m) if m.is_dir() => files(&p).unwrap_or_default(),
            Ok(m) => vec![(p.clone(), m.len())],
            Err(_) => continue,
        };
        for (f, _) in &in_it {
            if mine.contains(&norm(f)) {
                out.videos += 1;
            } else {
                out.others += 1;
                *kinds.entry(f.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default()).or_default() += 1;
            }
        }
        out.paths.push((p, in_it.iter().map(|f| f.1).sum()));
    }
    let mut kinds: Vec<(String, usize)> = kinds.into_iter().filter(|k| !k.0.is_empty()).collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.kinds = kinds.into_iter().map(|k| k.0).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up library: what deleting takes, by path below it.
    fn takes(files: &[&str], roots: &[&str], these: &[&str]) -> (Vec<String>, usize, usize) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("vrv-delete-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        for f in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, if f.contains("empty") { &b""[..] } else { b"12345" }).unwrap();
        }
        let at = |p: &str| dir.join(p).to_string_lossy().into_owned();
        let videos: Vec<String> = files.iter().filter(|f| is_video(Path::new(f)) && !f.contains("empty") && these.iter().any(|t| Path::new(f).parent() == Some(Path::new(t)))).map(|f| at(f)).collect();
        let p = plan(&videos, &these.iter().map(|t| at(t)).collect::<Vec<_>>(), &roots.iter().map(|r| at(r)).collect::<Vec<_>>());
        assert_eq!(p.bytes() % 5, 0);
        let paths = p.paths.iter().map(|(x, _)| x.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/")).collect();
        let _ = std::fs::remove_dir_all(&dir);
        (paths, p.videos, p.others)
    }

    #[test]
    fn a_season_or_the_whole_show() {
        let geass = ["TV/Code Geass/Season 01/S01E01.mkv", "TV/Code Geass/Season 01/S01E01.ass", "TV/Code Geass/Season 02/S02E01.mkv", "TV/Code Geass/cover.jpg", "TV/Dark/01.mkv"];
        assert_eq!(takes(&geass, &["TV"], &["TV/Code Geass/Season 02"]), (vec!["TV/Code Geass/Season 02".into()], 1, 0));
        assert_eq!(takes(&geass, &["TV"], &["TV/Code Geass/Season 01", "TV/Code Geass/Season 02"]), (vec!["TV/Code Geass".into()], 2, 2));
        // The last one that was left: its folder with it.
        assert_eq!(takes(&geass[2..], &["TV"], &["TV/Code Geass/Season 02"]), (vec!["TV/Code Geass".into()], 1, 1));
        // Releases side by side, and a batch with numbered folders.
        let night = ["TV/Night.S01.1080p/Night.S01E01.mkv", "TV/Night.S02.1080p/Night.S02E01.mkv"];
        assert_eq!(takes(&night, &["TV"], &["TV/Night.S01.1080p", "TV/Night.S02.1080p"]).0, ["TV/Night.S01.1080p", "TV/Night.S02.1080p"]);
        let ghoul = ["TV/(CBB) Tokyo Ghoul - The Complete Series/01. Tokyo Ghoul/01.mkv", "TV/(CBB) Tokyo Ghoul - The Complete Series/01. Tokyo Ghoul/Extra/NCED.mkv", "TV/(CBB) Tokyo Ghoul - The Complete Series/02. Tokyo Ghoul √A/01.mkv"];
        let all = ["TV/(CBB) Tokyo Ghoul - The Complete Series/01. Tokyo Ghoul", "TV/(CBB) Tokyo Ghoul - The Complete Series/01. Tokyo Ghoul/Extra", "TV/(CBB) Tokyo Ghoul - The Complete Series/02. Tokyo Ghoul √A"];
        assert_eq!(takes(&ghoul, &["TV"], &all), (vec!["TV/(CBB) Tokyo Ghoul - The Complete Series".into()], 3, 0));
        assert_eq!(takes(&ghoul, &["TV"], &all[..2]).0, [all[0]]);
    }

    #[test]
    fn what_isnt_its_own_stays() {
        // Loose in the library folder: only its files and what's named after
        // them. The folder itself never goes.
        let loose = ["TV/Show - 01.mkv", "TV/Show - 01.en.ass", "TV/Show - 01.nfo", "TV/Show - 010.txt", "TV/notes.txt", "TV/Dark/01.mkv"];
        assert_eq!(takes(&loose, &["TV"], &["TV"]), (vec!["TV/Show - 01.en.ass".into(), "TV/Show - 01.mkv".into(), "TV/Show - 01.nfo".into()], 1, 2));
        // Another show inside its folder.
        let both = ["TV/Bleach/001.mkv", "TV/Bleach/001.srt", "TV/Bleach/Naruto/01.mkv"];
        assert_eq!(takes(&both, &["TV"], &["TV/Bleach"]), (vec!["TV/Bleach/001.mkv".into(), "TV/Bleach/001.srt".into()], 1, 1));
        // Its season goes; a folder of several shows stays, also when it was
        // the last one in there.
        assert_eq!(takes(&["TV/New/Dark/Season 1/01.mkv"], &["TV"], &["TV/New/Dark/Season 1"]).0, ["TV/New/Dark"]);
        assert_eq!(takes(&["TV/Downloads/Dark/01.mkv"], &["TV"], &["TV/Downloads/Dark"]).0, ["TV/Downloads/Dark"]);
        // A library folder in another one, and one that's nobody's.
        assert_eq!(takes(&["TV/Kids/Season 1/01.mkv"], &["TV", "TV/Kids"], &["TV/Kids/Season 1"]).0, ["TV/Kids/Season 1"]);
        assert_eq!(takes(&["Other/Dark/01.mkv"], &["TV"], &["Other/Dark"]).0, ["Other/Dark/01.mkv"]);
        // An empty placeholder is no other show's video.
        assert_eq!(takes(&["TV/Dark/01.mkv", "TV/Dark/empty.mkv"], &["TV"], &["TV/Dark"]), (vec!["TV/Dark".into()], 1, 1));
    }
}
