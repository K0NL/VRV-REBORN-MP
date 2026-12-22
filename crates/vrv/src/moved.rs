//! Follows videos that were moved or renamed outside VRV: in Explorer, to
//! another drive, or another release put in an old one's place. What VRV
//! remembers goes by where a file is, so its progress and its show's picks
//! have to go along to where it is now. Only says what went where: it's
//! handed the library's files and asks `there` about old places.
//!
//! It never picks one of two, never replaces what a file has of its own, and
//! leaves alone what it finds no place for.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::library::{Progress, clean_title, episode_number, season_of};
use crate::series::{Kind, file_kind, is_generic, junk_word, season_named, series_name, tokens};

/// Whether something is still where it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum There {
    Yes,
    No,
    /// Its drive isn't connected, so that can't be said.
    Away,
}

/// `keep`: the old place keeps its record as well, its drive may come back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: String,
    pub to: String,
    pub keep: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moves {
    pub files: Vec<Move>,
    /// Shows' folders.
    pub shows: Vec<Move>,
}

pub struct Library<'a> {
    /// Its videos now.
    pub files: &'a [String],
    pub progress: &'a BTreeMap<String, Progress>,
    /// The shows' folders something is noted for.
    pub shows: &'a [String],
    /// Both folders are matched to the same title.
    pub same_title: &'a dyn Fn(&str, &str) -> bool,
    /// The first folder has something noted that the second lacks.
    pub useful: &'a dyn Fn(&str, &str) -> bool,
    /// A file, or a folder with videos in it.
    pub there: &'a dyn Fn(&str) -> There,
}

/// How it's known where a folder's videos are now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// They're still in it.
    Same,
    /// Files from it are in the other one.
    Files,
    /// The other one is called the same, or matched to the same title.
    Name,
}

fn low(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn leaf(p: &str) -> &str {
    p.rsplit(['\\', '/']).find(|x| !x.is_empty()).unwrap_or(p)
}

fn up(p: &str) -> &str {
    p.trim_end_matches(['\\', '/']).rsplit_once(['\\', '/']).map_or("", |x| x.0)
}

fn stem(file: &str) -> &str {
    let name = leaf(file);
    name.rsplit_once('.').map_or(name, |x| x.0)
}

/// Two folders are called the same. A season's ("Season 1") has to be in
/// folders of the same name, too.
fn same_name(a: &str, b: &str) -> bool {
    let (x, y) = (leaf(a), leaf(b));
    !x.is_empty() && x.to_lowercase() == y.to_lowercase() && (!is_generic(x) || same_name(up(a), up(b)))
}

/// "s01e05", "ep05", "05v2", "05": what counts episodes in a name.
fn counts(w: &str) -> bool {
    let word = w.trim_end_matches(|c: char| c.is_ascii_digit());
    let coded = w.contains(|c: char| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_digit() || matches!(c, 's' | 'e' | 'p' | 'v' | 'x'));
    coded || word.is_empty() || matches!(word, "s" | "e" | "ep" | "eps" | "episode" | "season" | "part" | "vol" | "op" | "ed" | "nc" | "ncop" | "nced" | "pv" | "ova" | "oad" | "movie" | "film" | "special" | "sp")
}

/// Words that say how a release was made, not what it is.
fn release_word(w: &str) -> bool {
    junk_word(w)
        || matches!(
            w,
            "dl" | "rip" | "dvd" | "dvdrip" | "hdtv" | "uhd" | "hdr" | "sdr" | "hi10p" | "av1" | "vp9" | "opus" | "aac" | "ac3" | "eac3" | "ddp" | "dts" | "flac" | "truehd" | "atmos" | "amzn" | "nf" | "cr" | "dsnp" | "hmax" | "uncensored" | "uncut" | "proper" | "repack" | "remastered" | "dub" | "dubbed" | "sub" | "subs" | "subbed" | "audio" | "eng" | "jpn"
        )
}

/// The name alone tells which video it is: "S01E05 - The Raid", not "S01E05"
/// or "Episode 5 1080p".
fn telling(file: &str) -> bool {
    let letters = |w: &String| w.chars().filter(|c| c.is_alphabetic()).map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>();
    tokens(&clean_title(stem(file))).iter().filter(|w| !counts(w) && !release_word(w)).map(letters).sum::<usize>() >= 6
}

/// An episode as its file's name and folder tell it.
struct Ep<'a> {
    file: &'a str,
    n: u32,
    season: u32,
    /// An opening, a special... not an episode.
    kind: Option<Kind>,
    /// The words before its number, the show's name mostly, and those after.
    show: Vec<String>,
    title: Vec<String>,
    /// It has no show's name, or the one its folder has: not one of many
    /// shows' files in a folder.
    own: bool,
}

fn episode(file: &str) -> Option<Ep<'_>> {
    let n = episode_number(stem(file))?;
    let all = tokens(&clean_title(stem(file)));
    // Its place in the name: "S01E03", else the last "03" ("3 Gatsu no Lion - 03").
    let ends = |w: &String| {
        let w = w.rsplit_once('v').filter(|(a, b)| a.ends_with(|c: char| c.is_ascii_digit()) && b.len() == 1).map_or(w.as_str(), |x| x.0);
        let digits = w.len() - w.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        counts(w) && w[w.len() - digits..].parse() == Ok(n)
    };
    let at = all.iter().position(|w| ends(w) && !w.bytes().all(|b| b.is_ascii_digit())).or_else(|| all.iter().rposition(ends))?;
    let show: Vec<String> = all[..at].iter().filter(|w| !counts(w)).cloned().collect();
    let title = all[at + 1..].iter().skip_while(|w| counts(w)).take_while(|w| !release_word(w)).cloned().collect();
    let season = season_of(file).or_else(|| season_named(leaf(up(file)))).unwrap_or(1);
    let own = show.is_empty() || agree(&show, &show_of(up(file)));
    Some(Ep { file, n, season, kind: file_kind(file), show, title, own })
}

/// The two can be the same episode of the same show. In a folder of loose
/// files another show's episode 5 is no match.
fn same_episode(a: &Ep, b: &Ep) -> bool {
    a.n == b.n && a.season == b.season && a.kind == b.kind && (!a.show.is_empty() && a.show.concat() == b.show.concat() || a.own && b.own)
}

/// Most of the shorter one's words are in the other. Small words don't count
/// while there are others.
fn agree(a: &[String], b: &[String]) -> bool {
    let real = |v: &[String]| -> BTreeSet<String> {
        let long: BTreeSet<String> = v.iter().filter(|w| w.chars().count() > 2 && !matches!(w.as_str(), "the" | "and" | "for")).cloned().collect();
        if long.is_empty() { v.iter().cloned().collect() } else { long }
    };
    let (a, b) = (real(a), real(b));
    let least = a.len().min(b.len());
    least > 0 && a.intersection(&b).count() * 3 >= least * 2
}

/// The show's name a folder gives, a season's folder that of the one above.
fn show_of(dir: &str) -> Vec<String> {
    match leaf(dir) {
        "" => Vec::new(),
        name if is_generic(name) => show_of(up(dir)),
        name => tokens(&series_name(name)),
    }
}

/// What's to be carried along, and where.
pub fn find(l: &Library) -> Moves {
    let at: HashMap<String, &str> = l.files.iter().map(|f| (low(f), f.as_str())).collect();
    let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
    let mut dirs: BTreeMap<String, &str> = BTreeMap::new();
    for f in l.files {
        by_name.entry(leaf(f).to_lowercase()).or_default().push(f);
        dirs.insert(low(up(f)), up(f));
    }
    let free = |f: &str| !l.progress.contains_key(f);
    // By where it is now. Of two records for one file the newest goes along.
    let mut found: BTreeMap<&str, (u64, &str, bool)> = BTreeMap::new();
    let mut lost: Vec<&str> = Vec::new();
    for (old, p) in l.progress {
        let old = old.as_str();
        match at.get(&low(old)) {
            Some(f) if *f == old => continue,
            // The same file, only its path is written another way.
            Some(f) => {
                if free(f) {
                    offer(&mut found, f, (p.updated, old, false));
                }
                continue;
            }
            None => {}
        }
        let all: Vec<&str> = by_name.get(&leaf(old).to_lowercase()).into_iter().flatten().copied().filter(|f| free(f)).collect();
        let near: Vec<&str> = all.iter().copied().filter(|f| same_name(up(old), up(f))).collect();
        let to = match (near.as_slice(), all.as_slice()) {
            ([one], _) => one,
            ([], [one]) if telling(old) => one,
            _ => {
                lost.push(old);
                continue;
            }
        };
        match (l.there)(old) {
            There::Yes => {}
            now => offer(&mut found, to, (p.updated, old, now == There::Away)),
        }
    }

    let goes_to = |dir: &str| -> Option<(&str, Why)> {
        if let Some(d) = dirs.get(&low(dir)) {
            return Some((d, Why::Same));
        }
        let mut went: BTreeMap<&str, usize> = BTreeMap::new();
        for to in found.iter().filter(|x| low(up(x.1.1)) == low(dir)).map(|x| *x.0) {
            *went.entry(up(to)).or_default() += 1;
        }
        let all: usize = went.values().sum();
        if let Some((to, _)) = went.iter().find(|x| x.1 * 2 > all) {
            return Some((to, Why::Files));
        }
        let only = |fits: &dyn Fn(&str) -> bool| {
            let mut c = dirs.values().copied().filter(|d| fits(d));
            c.next().filter(|_| c.next().is_none())
        };
        only(&|d| same_name(dir, d)).or_else(|| only(&|d| (l.same_title)(dir, d))).map(|d| (d, Why::Name))
    };

    // The rest by season and episode, in the folder theirs is now.
    let mut by_dir: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    lost.iter().for_each(|f| by_dir.entry(up(f)).or_default().push(f));
    let mut more = Vec::new();
    for (dir, olds) in by_dir {
        let Some((to, _)) = goes_to(dir) else { continue };
        let here: Vec<&str> = l.files.iter().map(String::as_str).filter(|f| up(f) == to).collect();
        if !here.iter().any(|f| free(f) && !found.contains_key(f)) {
            continue;
        }
        let here: Vec<Ep> = here.into_iter().filter_map(episode).collect();
        let (mut pairs, mut alike, mut unlike, mut none) = (Vec::new(), 0, 0, 0);
        for a in olds.into_iter().filter_map(episode) {
            let c: Vec<&Ep> = here.iter().filter(|b| same_episode(&a, b)).collect();
            let [b] = c.as_slice() else {
                none += c.is_empty() as usize;
                continue;
            };
            match (a.title.is_empty() || b.title.is_empty(), agree(&a.title, &b.title)) {
                (true, _) => {}
                (_, true) => alike += 1,
                _ => unlike += 1,
            }
            pairs.push((a.file, b.file));
        }
        // Their titles say whether both count the same way. Without any, a
        // number that isn't there says they don't ("Show - 26" and "S02E01").
        if if alike + unlike > 0 { unlike * 2 <= alike } else { none == 0 } {
            more.extend(pairs);
        }
    }
    let mut renamed = BTreeMap::new();
    for (old, to) in more {
        if free(to) && !found.contains_key(to) && (l.there)(old) == There::No {
            offer(&mut renamed, to, (l.progress[old].updated, old, false));
        }
    }

    let mut shows = Vec::new();
    for old in l.shows.iter().filter(|s| !dirs.contains_key(&low(s))) {
        let Some((to, why)) = goes_to(old) else { continue };
        if !(l.useful)(old, to) {
            continue;
        }
        match (l.there)(old) {
            There::No => shows.push(Move { from: old.clone(), to: to.into(), keep: false }),
            There::Away if why == Why::Files => shows.push(Move { from: old.clone(), to: to.into(), keep: true }),
            _ => {}
        }
    }
    found.append(&mut renamed);
    let files = found.into_iter().map(|(to, (_, from, keep))| Move { from: from.into(), to: to.into(), keep }).collect();
    Moves { files, shows }
}

fn offer<'a>(found: &mut BTreeMap<&'a str, (u64, &'a str, bool)>, to: &'a str, by: (u64, &'a str, bool)) {
    let had = found.entry(to).or_insert(by);
    if by.0 > had.0 {
        *had = by;
    }
}

/// Carries records along. One the new place has already stays, and the old
/// one with it.
pub fn carry<V: Clone>(map: &mut BTreeMap<String, V>, moves: &[Move]) {
    for m in moves.iter().filter(|m| m.from != m.to) {
        if map.contains_key(&m.to) {
            continue;
        }
        let v = if m.keep { map.get(&m.from).cloned() } else { map.remove(&m.from) };
        if let Some(v) = v {
            map.insert(m.to.clone(), v);
        }
    }
}

/// Looks at the disk. A drive is only asked for once.
pub fn on_disk() -> impl Fn(&str) -> There {
    let drives = std::cell::RefCell::new(HashMap::<String, bool>::new());
    move |p: &str| {
        let path = std::path::Path::new(p);
        match std::fs::metadata(path) {
            Ok(m) if !m.is_dir() => There::Yes,
            Ok(_) => {
                // A folder that was emptied may be left behind.
                let video = |e: std::fs::DirEntry| e.path().extension().is_some_and(|x| crate::library::VIDEO_EXT.contains(&x.to_string_lossy().to_lowercase().as_str()));
                if std::fs::read_dir(path).is_ok_and(|d| d.flatten().any(video)) { There::Yes } else { There::No }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(root) = path.ancestors().last().map(|r| r.to_string_lossy().into_owned()).filter(|r| !r.is_empty()) else { return There::No };
                let there = *drives.borrow_mut().entry(root).or_insert_with_key(|r| std::fs::metadata(r).is_ok());
                if there { There::No } else { There::Away }
            }
            // It's there, but may not be looked at, or its disk isn't ready.
            Err(_) => There::Yes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(updated: u64) -> Progress {
        Progress { pos: 60.0 * updated as f64, dur: 1420.0, updated, watched: false }
    }

    struct World {
        files: Vec<String>,
        progress: BTreeMap<String, Progress>,
        shows: Vec<String>,
        titles: Vec<(&'static str, i64)>,
        /// Still on the disk, or on a drive that's away.
        there: Vec<(&'static str, There)>,
    }

    impl World {
        fn new(files: &[&str], old: &[(&str, u64)]) -> World {
            World {
                files: files.iter().map(|f| f.to_string()).collect(),
                progress: old.iter().map(|(f, n)| (f.to_string(), seen(*n))).collect(),
                shows: Vec::new(),
                titles: Vec::new(),
                there: Vec::new(),
            }
        }

        fn find(&self) -> Moves {
            let id = |k: &str| self.titles.iter().find(|t| t.0 == k).map(|t| t.1);
            find(&Library {
                files: &self.files,
                progress: &self.progress,
                shows: &self.shows,
                same_title: &|a, b| id(a).is_some() && id(a) == id(b),
                useful: &|_, _| true,
                there: &|p| self.there.iter().find(|t| p.starts_with(t.0)).map_or(There::No, |t| t.1),
            })
        }

        fn files(&self) -> Vec<(String, String)> {
            self.find().files.into_iter().map(|m| (m.from, m.to)).collect()
        }
    }

    fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
        all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn to_another_drive() {
        let mut w = World::new(
            &[
                r"F:\TV\Code Geass\Season 01\S01E01.mkv",
                r"F:\TV\Code Geass\Season 01\S01E02.mkv",
                r"F:\TV\Bleach (2004)\Season 01\S01E01.mkv",
                r"F:\TV\Magic Man\Magic Man - 03 [1080p].mkv",
            ],
            &[(r"E:\Tv\Code Geass\Season 01\S01E01.mkv", 5), (r"E:\Tv\Bleach (2004)\Season 01\S01E01.mkv", 6), (r"E:\Tv\new\Magic Man - 03 [1080p].mkv", 7), (r"E:\Tv\Gone Show\S01E02.mkv", 8)],
        );
        w.shows = vec![r"E:\Tv\Code Geass\Season 01".into(), r"E:\Tv\Gone Show".into()];
        let m = w.find();
        let files: Vec<(&str, &str)> = m.files.iter().map(|m| (m.from.as_str(), m.to.as_str())).collect();
        // The only "S01E02" is another show's: it stays where it was.
        assert_eq!(files, [
            (r"E:\Tv\Bleach (2004)\Season 01\S01E01.mkv", r"F:\TV\Bleach (2004)\Season 01\S01E01.mkv"),
            (r"E:\Tv\Code Geass\Season 01\S01E01.mkv", r"F:\TV\Code Geass\Season 01\S01E01.mkv"),
            (r"E:\Tv\new\Magic Man - 03 [1080p].mkv", r"F:\TV\Magic Man\Magic Man - 03 [1080p].mkv"),
        ]);
        assert_eq!(m.shows, [Move { from: r"E:\Tv\Code Geass\Season 01".into(), to: r"F:\TV\Code Geass\Season 01".into(), keep: false }]);
    }

    #[test]
    fn what_a_file_has_of_its_own_stays() {
        let old = r"E:\Tv\Show\Some Show - 01.mkv";
        let new = r"F:\TV\Show\Some Show - 01.mkv";
        assert!(World::new(&[new], &[(old, 9), (new, 1)]).files().is_empty());
        // Still there: a copy, not a move.
        let mut w = World::new(&[new], &[(old, 9)]);
        w.there = vec![(old, There::Yes)];
        assert_eq!(w.find(), Moves::default());
        // Its drive isn't connected: the copy gets it, and it stays there, too.
        w.there = vec![(r"E:\", There::Away)];
        assert_eq!(w.find().files, [Move { from: old.into(), to: new.into(), keep: true }]);
        // Two old places: the newest one.
        let older = r"D:\anime\Some Show - 01.mkv";
        assert_eq!(World::new(&[new], &[(old, 9), (older, 3)]).files(), pairs(&[(old, new)]));
        // Written another way, it's the same file.
        assert_eq!(World::new(&[r"E:\TV\Show\01.mkv"], &[(r"E:\Tv\Show\01.mkv", 1)]).files(), pairs(&[(r"E:\Tv\Show\01.mkv", r"E:\TV\Show\01.mkv")]));
    }

    #[test]
    fn never_one_of_two() {
        // The same name in two shows, neither of them where it was.
        let files = [r"F:\TV\A\S01E01 - The Beginning.mkv", r"F:\TV\B\S01E01 - The Beginning.mkv"];
        assert!(World::new(&files, &[(r"E:\Tv\C\S01E01 - The Beginning.mkv", 1)]).files().is_empty());
        assert_eq!(World::new(&files, &[(r"E:\Tv\B\S01E01 - The Beginning.mkv", 1)]).files(), pairs(&[(r"E:\Tv\B\S01E01 - The Beginning.mkv", files[1])]));
        // Two versions of the episode that was renamed.
        let files = [r"F:\TV\Show\Show - S01E01 v1.mkv", r"F:\TV\Show\Show - S01E01 v2.mkv"];
        assert!(World::new(&files, &[(r"E:\Tv\Show\Show - 01.mkv", 1)]).files().is_empty());
    }

    #[test]
    fn moved_and_renamed() {
        let mut w = World::new(
            &[
                r"F:\TV\Shangri-La Frontier (2023)\Season 01\Shangri-La Frontier - S01E01 - What Do You Play Games For.mkv",
                r"F:\TV\Shangri-La Frontier (2023)\Season 01\Shangri-La Frontier - S01E02 - A Peculiar One.mkv",
                r"F:\TV\Shangri-La Frontier (2023)\Season 02\Shangri-La Frontier - S02E01 - Another One.mkv",
                r"F:\TV\Overgeared\Season 01\S01E12 - Satisfy [en-US+ja-JP] [K0NL] [AV1] [1080p] [WebDL].mkv",
            ],
            &[
                (r"E:\Tv\Shangri-La Frontier (2023)\Season 01\Shangri-La Frontier - 01 - What Do You Play Games For.mkv", 1),
                (r"E:\Tv\Shangri-La Frontier (2023)\Season 01\Shangri-La Frontier - 02 - A Peculiar One.mkv", 2),
                (r"E:\Tv\Overgeared\Overgeared\Season 01\S01E12 - Satisfy [K0NL] [AV1] [Dual Audio] [1080p].mkv", 4),
                (r"E:\Tv\Overgeared\Overgeared\Season 01\S01E12 - Satisfy [en-US+ja-JP].mkv", 3),
            ],
        );
        w.shows = vec![r"E:\Tv\Shangri-La Frontier (2023)\Season 01".into()];
        let m = w.find();
        let from: Vec<u64> = m.files.iter().map(|m| w.progress[&m.from].updated).collect();
        let to: Vec<&str> = m.files.iter().map(|m| m.to.as_str()).collect();
        // Of the two for one episode, the newer.
        assert_eq!((from, to), (vec![4, 1, 2], vec![w.files[3].as_str(), &w.files[0], &w.files[1]]));
        assert_eq!(m.shows[0].to, r"F:\TV\Shangri-La Frontier (2023)\Season 01");
    }

    #[test]
    fn renamed_where_it_is() {
        let new = r"D:\anime\Frieren\Frieren - S01E05 - Phantoms of the Dead.mkv";
        assert_eq!(World::new(&[new, r"D:\anime\Frieren\Frieren - S01E06.mkv"], &[(r"D:\anime\Frieren\[SubsPlease] Frieren - 05 (1080p).mkv", 1)]).files(), pairs(&[(r"D:\anime\Frieren\[SubsPlease] Frieren - 05 (1080p).mkv", new)]));
        // Loose files: another show's episode 5, and another film.
        let loose = [r"D:\anime\Bleach - 05.mkv", r"D:\anime\Ocean's 13.mkv", r"D:\anime\The Office - 02.mkv"];
        assert!(World::new(&loose, &[(r"D:\anime\Frieren - 05.mkv", 1), (r"D:\anime\Apollo 13.mkv", 2), (r"D:\anime\The Boys - 02.mkv", 3)]).files().is_empty());
        assert_eq!(World::new(&[r"D:\anime\Bleach S01E05.mkv", loose[1]], &[(r"D:\anime\Bleach - 05 [x265].mkv", 1)]).files().len(), 1);
        // An opening isn't the episode.
        assert!(World::new(&[r"D:\anime\Frieren\Frieren - NCOP 05.mkv"], &[(r"D:\anime\Frieren\Frieren - 05.mkv", 1)]).files().is_empty());
    }

    #[test]
    fn numbers_that_mean_something_else() {
        // Counted on over the seasons before, by season now.
        let new: Vec<String> = (1..=24).map(|n| format!(r"F:\TV\Show\Season 2\S02E{n:02}.mkv")).collect();
        let new: Vec<&str> = new.iter().map(String::as_str).collect();
        let old: Vec<String> = (20..=28).map(|n| format!(r"E:\Tv\Show\Season 2\Show - {n}.mkv")).collect();
        let old: Vec<(&str, u64)> = old.iter().map(|f| (f.as_str(), 1)).collect();
        assert!(World::new(&new, &old).files().is_empty());
        assert_eq!(World::new(&new, &old[..5]).files().len(), 5);
        // Their titles tell.
        let new = [r"F:\TV\Show\Season 2\S02E13 - The Harbour.mkv", r"F:\TV\Show\Season 2\S02E14 - Two Letters.mkv"];
        let old = [(r"E:\Tv\Show\Season 2\Show - 13 - A New Start.mkv", 1), (r"E:\Tv\Show\Season 2\Show - 14 - Night Train.mkv", 1)];
        assert!(World::new(&new, &old).files().is_empty());
    }

    #[test]
    fn a_folder_with_another_name() {
        let new = [r"F:\TV\Attack on Titan\S01E01.mkv", r"F:\TV\Attack on Titan\S01E02.mkv"];
        let mut w = World::new(&new, &[(r"E:\Tv\Shingeki no Kyojin\Shingeki no Kyojin - 01.mkv", 1)]);
        w.shows = vec![r"E:\Tv\Shingeki no Kyojin".into()];
        assert_eq!(w.find(), Moves::default());
        // Matched to the same title: then it's the same show.
        w.titles = vec![(r"E:\Tv\Shingeki no Kyojin", 16498), (r"F:\TV\Attack on Titan", 16498)];
        let m = w.find();
        assert_eq!((m.files.len(), m.shows.len(), m.files[0].to.as_str()), (1, 1, new[0]));
        // Its files say it, whatever it's called; also from a drive that's away.
        let mut w = World::new(&[r"F:\TV\B\Some Show - 01.mkv"], &[(r"E:\Tv\A\Some Show - 01.mkv", 1)]);
        w.shows = vec![r"E:\Tv\A".into()];
        w.there = vec![(r"E:\", There::Away)];
        assert_eq!(w.find().shows, [Move { from: r"E:\Tv\A".into(), to: r"F:\TV\B".into(), keep: true }]);
    }

    #[test]
    fn records_go_along() {
        let mut map: BTreeMap<String, u8> = [("a".to_string(), 1), ("b".to_string(), 2), ("c".to_string(), 3), ("d".to_string(), 4)].into();
        let go = |from: &str, to: &str, keep| Move { from: from.into(), to: to.into(), keep };
        carry(&mut map, &[go("a", "x", false), go("b", "y", true), go("c", "d", false), go("none", "z", false)]);
        assert_eq!(map, [("x", 1), ("b", 2), ("y", 2), ("c", 3), ("d", 4)].map(|(k, v)| (k.to_string(), v)).into());
    }

    #[test]
    fn asks_the_disk() {
        let d = std::env::temp_dir().join(format!("vrv-moved-{}", std::process::id()));
        std::fs::create_dir_all(d.join("full")).unwrap();
        std::fs::create_dir_all(d.join("bare")).unwrap();
        std::fs::write(d.join("full/a.MKV"), b"x").unwrap();
        std::fs::write(d.join("bare/a.nfo"), b"x").unwrap();
        let ask = on_disk();
        let at = |p: &str| ask(&d.join(p).to_string_lossy());
        assert_eq!((at("full/a.MKV"), at("full"), at("bare"), at("none/b.mkv")), (There::Yes, There::Yes, There::No, There::No));
        // A drive letter nobody has.
        if let Some(free) = ('D'..='Z').rev().find(|c| std::fs::metadata(format!(r"{c}:\")).is_err()) {
            assert_eq!(ask(&format!(r"{free}:\Tv\a.mkv")), There::Away);
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
