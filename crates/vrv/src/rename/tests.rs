use super::*;
use crate::series::{Folder, group};

/// A path as a test writes it, for the system it runs on.
fn p(path: &str) -> String {
    path.replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// A library on disk: files of a byte where the names say.
struct Lib {
    root: PathBuf,
    shows: Vec<Show>,
}

/// AniList's entry: id, title, format, year, episodes.
type Entry<'a> = Option<(i64, &'a str, &'a str, i64, i64)>;

const NOW: Duration = Duration::ZERO;

fn free() -> InUse {
    InUse::default()
}

fn torrents(paths: &[&str]) -> InUse {
    InUse::new(paths.iter().map(|p| p.to_string()), [])
}

fn watched(paths: &[&str]) -> InUse {
    InUse::new([], paths.iter().map(|p| p.to_string()))
}

impl Lib {
    fn new(name: &str) -> Lib {
        let root = std::env::temp_dir().join(format!("vrv-names-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Lib { root, shows: Vec::new() }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(p(rel)).to_string_lossy().into_owned()
    }

    fn touch(&self, rel: &str) {
        let f = self.root.join(p(rel));
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, b"x").unwrap();
    }

    /// A show's folder with these files (name, number).
    fn show(&mut self, folder: &str, files: &[(&str, Option<u32>)], anilist: Entry, titles: &[(u32, &str)]) {
        for (f, _) in files {
            self.touch(&format!("{folder}/{f}"));
        }
        let (is, title, format, year, episodes) = anilist.map(|a| (Some(format!("anilist-{}", a.0)), a.1, a.2, Some(a.3), Some(a.4))).unwrap_or((None, "", "", None, None));
        let known = |n: &Option<u32>| titles.iter().find(|t| Some(t.0) == *n).map(|t| t.1.to_string());
        self.shows.push(Show {
            key: self.path(folder),
            videos: files.iter().map(|(f, n)| Video { path: self.path(&format!("{folder}/{f}")), number: *n, known: known(n), ..Default::default() }).collect(),
            is,
            title: title.into(),
            format: format.into(),
            year,
            episodes,
            ..Show::default()
        });
    }

    fn roots(&self) -> Vec<String> {
        vec![self.root.to_string_lossy().into_owned()]
    }

    fn series(&self, roots: &[String]) -> Vec<Series> {
        let folders: Vec<Folder> = self
            .shows
            .iter()
            .map(|s| Folder {
                key: s.key.clone(),
                files: s.videos.iter().map(|v| v.path.clone()).collect(),
                anilist: s.is.as_ref().filter(|_| !s.tmdb).and_then(|i| i.split_once('-')?.1.parse().ok()),
                format: s.format.clone(),
                title: s.title.clone(),
                romaji: String::new(),
                tmdb: s.is.clone().filter(|_| s.tmdb),
                films_tv: s.tmdb,
            })
            .collect();
        group(&folders, roots)
    }

    fn plans(&self, used: &InUse) -> Vec<Plan> {
        plan(&self.series(&self.roots()), &self.shows, &self.roots(), used)
    }

    /// The library as it's read again under the new names.
    fn read_again(&mut self, done: &[Item]) {
        for sh in &mut self.shows {
            sh.key = moved(done, &sh.key).unwrap_or(sh.key.clone());
            for v in &mut sh.videos {
                v.path = moved(done, &v.path).unwrap_or(v.path.clone());
                v.number = library::episode_number(&Path::new(&v.path).file_stem().unwrap().to_string_lossy());
            }
        }
    }

    /// Every file and folder below the library, relative, sorted.
    fn tree(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let f = e.path();
                out.push(f.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                if f.is_dir() {
                    walk(&f, root, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &self.root, &mut out);
        out.sort();
        out
    }

    /// Renames as "old -> new" names, relative to the library.
    fn lines(&self, items: &[Item]) -> Vec<String> {
        let rel = |f: &str| f[self.root.to_string_lossy().len() + 1..].replace('\\', "/");
        items.iter().map(|i| format!("{} -> {}", rel(&i.from), leaf(&i.to))).collect()
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn by_title<'a>(plans: &'a [Plan], t: &str) -> &'a Plan {
    plans.iter().find(|p| p.title == t).unwrap_or_else(|| panic!("no plan {t}: {:?}", plans.iter().map(|p| &p.title).collect::<Vec<_>>()))
}

/// A library like a real one, in a folder of its own for each test (they run
/// at the same time).
fn library(name: &str) -> Lib {
    let mut l = Lib::new(name);
    let saga = "Saga of Tanya The evil";
    // Season 1 is matched to the movie; the TV entry is on season 2's folder.
    l.show(&format!("{saga}/Season 1"), &[("Saga - S01E01 - The Devil.mkv", Some(1)), ("Saga - S01E02.mkv", Some(2))], Some((100878, "Saga of Tanya the Evil - the Movie -", "MOVIE", 2019, 1)), &[(1, "The Movie")]);
    l.touch(&format!("{saga}/Season 1/Saga - S01E01 - The Devil.en.ass"));
    l.show(&format!("{saga}/Season 2"), &[("Saga.S02E01.mkv", Some(1))], Some((21613, "Saga of Tanya the Evil", "TV", 2017, 12)), &[(1, "The Devil of the Rhine")]);
    l.show(&format!("{saga}/Specials"), &[("Saga - S00E15 - Movie.mkv", Some(15))], None, &[]);
    l.show(&format!("{saga}/Trailers"), &[("Trailer 1.mkv", Some(1))], None, &[]);
    let night = Some((141391, "Call of the Night", "TV", 2022, 13));
    l.show("Call.of.the.Night.S01.1080p.BluRay", &[("Call.of.the.Night.S01E01.1080p.mkv", Some(1))], night, &[(1, "Night Flight")]);
    l.show("Call.of.the.Night.S02.1080p.BluRay", &[("Call.of.the.Night.S02E01.1080p.mkv", Some(1))], night, &[(1, "Night Flight")]);
    l.show("[Anime Time] Bleach Complete Series & Movies/Season 1 - The Substitute", &[("Bleach - 07 - Greetings.mkv", Some(7))], None, &[]);
    l.show("[Anime Time] Bleach Complete Series & Movies/Season 13 - Zanpakuto", &[("Bleach - 252 - Byakuya.mkv", Some(252))], None, &[]);
    l.show(
        "Bleach",
        &[("Bleach - 01 - A Shinigami is Born!.mkv", Some(1)), ("Bleach - 02 - The Work of a Shinigami.mkv", Some(2)), ("Bleach - 03 - Sibling Rivalry.mkv", Some(3)), ("Bleach - Special 1 - Jump Festa 2004.mkv", Some(1))],
        Some((269, "Bleach", "TV", 2004, 366)),
        &[(1, "A Shinigami Is Born!"), (2, "A Shinigami's Work"), (3, "Untitled")],
    );
    l.show("Unmatched Show", &[("Unmatched Show - 01.mkv", Some(1))], None, &[]);
    l
}

#[test]
fn plans_a_library() {
    let l = library("plan");
    let plans = l.plans(&free());
    // Saga: named by the TV entry (the movie on season 1 doesn't name it), one
    // show folder, seasons numbered, the subtitle file along, and a warning.
    let saga = by_title(&plans, "Saga of Tanya the Evil (2017)");
    assert_eq!(l.lines(&saga.folders), ["Saga of Tanya The evil -> Saga of Tanya the Evil (2017)", "Saga of Tanya The evil/Season 1 -> Season 01", "Saga of Tanya The evil/Season 2 -> Season 02"]);
    assert_eq!(
        l.lines(&saga.files),
        [
            "Saga of Tanya The evil/Season 1/Saga - S01E01 - The Devil.mkv -> The Devil - Saga of Tanya the Evil - S01E01.mkv",
            "Saga of Tanya The evil/Season 1/Saga - S01E01 - The Devil.en.ass -> The Devil - Saga of Tanya the Evil - S01E01.en.ass",
            "Saga of Tanya The evil/Season 1/Saga - S01E02.mkv -> Saga of Tanya the Evil - S01E02.mkv",
            "Saga of Tanya The evil/Season 2/Saga.S02E01.mkv -> Saga of Tanya the Evil - S02E01.mkv",
        ]
    );
    // (Its title is in the new name: nothing to keep.)
    assert!(saga.files.iter().all(|i| i.title.is_empty()));
    assert_eq!(saga.episodes, 3);
    assert!(saga.warnings.len() == 1 && saga.warnings[0].contains("has 2 episodes but AniList lists 1") && !saga.on, "{:?}", saga.warnings);
    // Seasons side by side: each folder says its season.
    let night = by_title(&plans, "Call of the Night (2022)");
    assert_eq!(l.lines(&night.folders), ["Call.of.the.Night.S01.1080p.BluRay -> Call of the Night (2022) - Season 1", "Call.of.the.Night.S02.1080p.BluRay -> Call of the Night (2022) - Season 2"]);
    assert_eq!(
        l.lines(&night.files),
        ["Call.of.the.Night.S01.1080p.BluRay/Call.of.the.Night.S01E01.1080p.mkv -> Night Flight - Call of the Night - S01E01.mkv", "Call.of.the.Night.S02.1080p.BluRay/Call.of.the.Night.S02E01.1080p.mkv -> Call of the Night - S02E01.mkv"]
    );
    assert!(night.on && night.warnings.is_empty() && night.notes.is_empty());
    // Bleach: the main folder is the show's; the batch folder and its "Season
    // N - arc" folders keep their names. "Season 13" holds episode 252, so the
    // show is numbered straight through: every episode keeps its number.
    // The title is AniList's, or the file's own where that has none
    // ("Untitled"). The special keeps its name.
    let bleach = by_title(&plans, "Bleach (2004)");
    assert_eq!(l.lines(&bleach.folders), ["Bleach -> Bleach (2004)"]);
    assert_eq!(
        l.lines(&bleach.files),
        [
            "[Anime Time] Bleach Complete Series & Movies/Season 1 - The Substitute/Bleach - 07 - Greetings.mkv -> Greetings - Bleach - E07.mkv",
            "[Anime Time] Bleach Complete Series & Movies/Season 13 - Zanpakuto/Bleach - 252 - Byakuya.mkv -> Byakuya - Bleach - E252.mkv",
            "Bleach/Bleach - 01 - A Shinigami is Born!.mkv -> A Shinigami Is Born! - Bleach - E01.mkv",
            "Bleach/Bleach - 02 - The Work of a Shinigami.mkv -> A Shinigami's Work - Bleach - E02.mkv",
            "Bleach/Bleach - 03 - Sibling Rivalry.mkv -> Sibling Rivalry - Bleach - E03.mkv",
        ]
    );
    assert_eq!(bleach.files.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["", "", "", "The Work of a Shinigami", ""]);
    for why in ["this show is in several folders", "1 file in “Bleach” keeps its name: its name says a special or an extra", "numbered straight through all seasons, and stay so: “Greetings - Bleach - E07”"] {
        assert!(bleach.notes.iter().any(|n| n.contains(why)), "{why}: {:?}", bleach.notes);
    }
    assert!(bleach.on && bleach.warnings.is_empty(), "{:?}", bleach.warnings);
    // Not matched: nothing to rename, and why.
    let none = by_title(&plans, "Unmatched Show");
    assert!(none.idle() && !none.on && !none.film && none.notes[0].contains("Nobody knows yet which show this is"));
}

/// Shows from TMDB are renamed like the others; films aren't.
#[test]
fn films_and_tv_folders() {
    let mut l = Lib::new("tmdb");
    let show = |l: &mut Lib, folder: &str, files: &[(&str, Option<u32>)], id: i64, title: &str, year, count: u32| {
        l.show(folder, files, Some((id, title, "TV", year, 0)), &[]);
        let s = l.shows.last_mut().unwrap();
        (s.tmdb, s.is, s.episodes, s.seasons) = (true, Some(format!("tv-{id}")), None, vec![(0, 3), (1, count), (2, count + 6)]);
    };
    show(&mut l, "Breaking.Bad.S01.1080p", &[("Breaking.Bad.S01E01.Pilot.1080p.mkv", Some(1)), ("Breaking.Bad.S01E02.mkv", Some(2))], 1396, "Breaking Bad", 2008, 7);
    show(&mut l, "Breaking.Bad.S02.1080p", &[("Breaking.Bad.S02E01.mkv", Some(1))], 1396, "Breaking Bad", 2008, 7);
    // One folder with all seasons in it.
    show(&mut l, "Dark", &[("Dark S01E01.mkv", Some(1)), ("Dark S02E01.mkv", Some(1))], 70523, "Dark", 2017, 10);
    // Numbered straight through: TMDB has 16 of these in another season.
    show(&mut l, "Long Show", &[("Long Show - 015.mkv", Some(15)), ("Long Show - 016.mkv", Some(16))], 5, "Long Show", 1999, 15);
    l.shows.last_mut().unwrap().videos[1].place = Some((2, 1));
    // More than there is of it.
    show(&mut l, "Short Show", &[("Short Show S01E01.mkv", Some(1)), ("Short Show S01E02.mkv", Some(2)), ("Short Show S01E03.mkv", Some(3))], 6, "Short Show", 2001, 2);
    l.shows.last_mut().unwrap().seasons = vec![(0, 9), (1, 2)];
    // Counted through where TMDB has seasons: 4 of 10 in the first.
    show(&mut l, "Hunter", &[("Hunter - S01E001.mkv", Some(1)), ("Hunter - S01E003.mkv", Some(3)), ("Hunter - S01E009.mkv", Some(9))], 8, "Hunter", 2011, 2);
    show(&mut l, "The Odyssey (2026)", &[("The.Odyssey.2026.2160p.mkv", None)], 7, "The Odyssey", 2026, 1);
    let film = l.shows.last_mut().unwrap();
    (film.film, film.format, film.is) = (true, "Film".into(), Some("movie-7".into()));
    let plans = l.plans(&free());
    let bad = by_title(&plans, "Breaking Bad (2008)");
    assert_eq!(l.lines(&bad.folders), ["Breaking.Bad.S01.1080p -> Breaking Bad (2008) - Season 1", "Breaking.Bad.S02.1080p -> Breaking Bad (2008) - Season 2"]);
    assert_eq!(
        l.lines(&bad.files),
        ["Breaking.Bad.S01.1080p/Breaking.Bad.S01E01.Pilot.1080p.mkv -> Pilot - Breaking Bad - S01E01.mkv", "Breaking.Bad.S01.1080p/Breaking.Bad.S01E02.mkv -> Breaking Bad - S01E02.mkv", "Breaking.Bad.S02.1080p/Breaking.Bad.S02E01.mkv -> Breaking Bad - S02E01.mkv"]
    );
    assert!(bad.on && bad.warnings.is_empty() && bad.files[0].title.is_empty(), "{bad:?}");
    let dark = by_title(&plans, "Dark (2017)");
    assert_eq!((l.lines(&dark.folders), l.lines(&dark.files)), (vec!["Dark -> Dark (2017)".to_string()], vec!["Dark/Dark S01E01.mkv -> Dark - S01E01.mkv".to_string(), "Dark/Dark S02E01.mkv -> Dark - S02E01.mkv".to_string()]));
    let long = by_title(&plans, "Long Show (1999)");
    assert!(long.on && long.warnings.is_empty(), "{:?}", long.warnings);
    assert_eq!(l.lines(&long.files), ["Long Show/Long Show - 015.mkv -> Long Show - E15.mkv", "Long Show/Long Show - 016.mkv -> Long Show - E16.mkv"]);
    let hunter = by_title(&plans, "Hunter (2011)");
    assert!(hunter.on && hunter.warnings.is_empty() && leaf(&hunter.files[2].to) == "Hunter - S01E09.mkv", "{hunter:?}");
    let short = by_title(&plans, "Short Show (2001)");
    assert!(!short.on && short.warnings[0].contains("has 3 episodes but TMDB lists 2 for “Short Show”"), "{:?}", short.warnings);
    let odyssey = by_title(&plans, "The Odyssey");
    assert!(odyssey.film && odyssey.idle() && !odyssey.on && odyssey.notes[0].contains("a film"));
}

#[test]
fn reads_a_file_name() {
    let show = [squash("Bleach")];
    let own = |stem: &str, e: u32| own_title(stem, e, &show);
    // The title after the number, whatever marks the number.
    for (stem, e, title) in [
        ("Bleach - 08 - June 17, a Memory of Rain", 8, "June 17, a Memory of Rain"),
        ("Bleach - 06 - Fight to the Death! Ichigo vs. Ichigo", 6, "Fight to the Death! Ichigo vs. Ichigo"),
        ("Berserk  E01 - The Branded Swordsman", 1, "The Branded Swordsman"),
        ("S01E02-Chilly Apothecary [8BFEA0FA]", 2, "Chilly Apothecary"),
        ("[Prof] S01E24 - To the Wandering, Blooming Flowers", 24, "To the Wandering, Blooming Flowers"),
        ("Show 2 - 02 - Second Time", 2, "Second Time"),
        ("S00E01 - Valentines of Crystal Polymorphism.mkv", 1, "Valentines of Crystal Polymorphism"),
        // A scene name: its dots are spaces, and its tags end the title.
        ("Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.JPN.AAC2.0.H.264.MSubs-ToonsHub", 3, "A Guardian Mouse"),
        ("Saga.of.Tanya.the.Evil.S02E12.Exit.REPACK.1080p.CR.WEB-DL.JPN.AAC2.0.H.264.MSubs-ToonsHub", 12, "Exit"),
    ] {
        assert_eq!(own(stem, e).as_deref(), Some(title), "{stem}");
    }
    // In front of the show's name, as the tool writes it: whatever it says.
    for (stem, e, title) in [
        ("The Day I Became a Shinigami - Bleach - S01E01", 1, "The Day I Became a Shinigami"),
        ("Byakuya - Bleach - E252", 252, "Byakuya"),
        ("Goodbye - Hello - Bleach - S01E05", 5, "Goodbye - Hello"),
        ("Goodbye, Bleach - Bleach - S01E05", 5, "Goodbye, Bleach"),
        ("Bleach Returns - Bleach - S01E05", 5, "Bleach Returns"),
        ("Special 3 (Part 1) - Bleach - S01E05-E06", 5, "Special 3 (Part 1)"),
        ("86 - Bleach - S01E05", 5, "86"),
    ] {
        assert_eq!(own(stem, e).as_deref(), Some(title), "{stem}");
        assert!(!extra_file(stem), "{stem}");
    }
    let long = [squash("Magic Repo Man - Dumped by My Party, I'll Cash In With a Cute Support Fairy"), squash("Magic Repo Man")];
    for (stem, title) in [("Cash In - Magic Repo Man - Dumped by My Party - S01E01", Some("Cash In")), ("Magic Repo Man - Dumped by My Party - S01E01", None), ("Cash In - Magic Repo Man - S01E01", Some("Cash In"))] {
        assert_eq!(own_title(stem, 1, &long).as_deref(), title, "{stem}");
    }
    // No title of its own.
    for (stem, e) in [
        ("Bleach - Bleach - S01E05", 5),
        ("Bleach - Thousand-Year Blood War - S01E05", 5),
        ("Kicking Turbo Granny's Ass - Dandadan - S01E05", 5),
        ("[Group] Bleach - S01E05", 5),
        ("[Judas] Hunter x Hunter (2011) - S01E001", 1),
        ("[Judas] Rurouni Kenshin (2023) - S01E01v2", 1),
        ("[Cleo]Drifters_-_01_(Dual Audio_10bit_BD1080p_x265)", 1),
        ("[Reaktor] Serial Experiments Lain - E01 [1080p][x265][10-bit][Dual-Audio]", 1),
        ("Call.of.the.Night.S01E01.1080p.BluRay.10-Bit.Dual-Audio.FLAC2.0.x265-YURASUKA", 1),
        ("[Erai-raws] Hotaru no Yomeiri - 01 [1080p CR WEBRip HEVC AAC][MultiSub][22A470FD]", 1),
        ("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01", 1),
        ("Bleach - 12 - END", 12),
        ("Bleach - 13 - Bleach", 13),
        ("Bleach - S01E05", 5),
        ("Bleach - 252", 252),
        ("Bleach", 1),
    ] {
        assert_eq!(own(stem, e), None, "{stem}");
    }
    // Specials and extras by their own names; an episode with such a word in
    // its title, or in its show's, is an episode.
    for stem in ["Bleach - Special 1 - Jump Festa Anime Tour 2004 - Memories in the Rain", "Show - OVA 2", "[Grp] Show - NCED01 [1080p]", "Show SP1", "Show - OVA", "Show Trailer", "Show - S00E02 - Special 2"] {
        assert!(extra_file(stem), "{stem}");
    }
    for stem in ["Bleach - 303 - Real World and Shinigami! The New Year Special!", "Bleach - 298 - Film! Festival! Shinigami Film Festival!", "Show - 05 - The Movie Star", "Show - S01E05", "Edens Zero - 03", "Special 7 - Special Crime Investigation Unit - S01E05", "Show.S01E05.1080p.WEB"] {
        assert!(!extra_file(stem), "{stem}");
    }
    assert_eq!(years_in("[Judas] Rurouni Kenshin (2023) (Season 01) [1080p][HEVC x265 10bit]"), [2023]);
    assert_eq!(years_in("Show [2016-2020] (BD 1080p)"), [2016, 2020]);
    assert!(years_in("Blade Runner 2049 (Season 1)").is_empty());
    // The show a file's own name says it is of.
    let show_names = show.clone();
    for (stem, e, show) in [
        ("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234]", 5, "sousounofrieren"),
        ("S01E01-Maomao [6846AA97]", 1, ""),
        ("The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL", 1, "theapothecarydiaries"),
        ("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01", 1, "kaguyasamaloveiswarseason2"),
        ("86 - Eighty Six - 05", 5, "86eightysix"),
        ("86 - Eighty Six - S01E05", 5, "eightysix"),
        ("Berserk  E01 - The Branded Swordsman", 1, "berserk"),
        ("Episode 07 - The Raid", 7, ""),
        ("05", 5, ""),
        // With a title in front of it: only the show's own name tells which
        // part is the show.
        ("The Day I Became a Shinigami - Bleach - S01E01", 1, "bleach"),
        ("Bleach Returns - Bleach - E252", 252, "bleach"),
        ("Bleach - Thousand-Year Blood War - S17E01", 1, "bleachthousandyearbloodwar"),
        ("[Group] Bleach - S01E05", 5, "bleach"),
        ("Kicking Turbo Granny's Ass - Dandadan - S01E04", 4, "dandadan"),
    ] {
        assert_eq!(show_in(stem, e, &show_names), show, "{stem}");
    }
    assert_eq!(show_in("86 - Eighty Six - S01E05", 5, &["86eightysix".to_string()]), "86eightysix");
    // One file for several episodes.
    for (stem, e, last) in [("Show - S01E05-E06 - Two in One", 5, Some(6)), ("Show - 05-06 [1080p]", 5, Some(6)), ("Show.S01E05E06.1080p", 5, Some(6)), ("Two - Show - S01E05-E06", 5, Some(6)), ("Show - S01E05-1080p", 5, None), ("Show - S01E05v2", 5, None), ("Show - 05 - 12 Angry Men", 5, None), ("Show - S01E05", 5, None)] {
        assert_eq!(through(stem, e), last, "{stem}");
    }
    // A title without its season, for names that say it themselves.
    for (title, bare) in [
        ("Mushoku Tensei: Jobless Reincarnation Season 2", "Mushoku Tensei: Jobless Reincarnation"),
        ("Attack on Titan Season 3 Part 2", "Attack on Titan"),
        ("Dr. STONE", "Dr. STONE"),
        ("Hunter x Hunter (2011)", "Hunter x Hunter (2011)"),
        ("Call of the Night 2nd Season", "Call of the Night"),
        ("Attack on Titan: The Final Season", "Attack on Titan: The Final Season"),
    ] {
        assert_eq!(bare_title(title), bare);
    }
}

#[test]
fn warns_about_matches_that_do_not_fit() {
    let mut l = Lib::new("fit");
    // The 2023 remake matched to the 1996 series: the folder's year says so.
    l.show(
        "[Judas] Rurouni Kenshin (2023) (Season 01) [1080p][HEVC x265 10bit]",
        &[("[Judas] Rurouni Kenshin (2023) - S01E01v2.mkv", Some(1)), ("[Judas] Rurouni Kenshin (2023) - S01E02v2.mkv", Some(2))],
        Some((45, "Rurouni Kenshin", "TV", 1996, 94)),
        &[(1, "The Handsome Swordsman of Legend")],
    );
    // Another show's episodes in the folder: their titles say so.
    l.show(
        "Steins;Gate 0 (2018)",
        &[
            ("Steins;Gate - S01E01 - Prologue to the Beginning and End.mkv", Some(1)),
            ("Steins;Gate - S01E02 - Time Travel Paranoia.mkv", Some(2)),
            ("Steins;Gate - S01E03 - Parallel World Paranoia.mkv", Some(3)),
            ("S00E01 - Valentines of Crystal Polymorphism.mkv.mkv", Some(1)),
        ],
        Some((21127, "Steins;Gate 0", "TV", 2018, 23)),
        &[(1, "Missing Link of the Annihilator -Absolute Zero-"), (2, "Epigraph of the Closed Curve -Closed Epigraph-"), (3, "Protocol of the Two-sided Gospel -X-Day Protocol-")],
    );
    // A long show: its numbers without zeros in front.
    l.show("[Judas] Hunter x Hunter (2011) - Episodes 001-148", &[("[Judas] Hunter x Hunter (2011) - S01E001.mkv", Some(1)), ("[Judas] Hunter x Hunter (2011) - S01E148.mkv", Some(148))], Some((11061, "Hunter x Hunter (2011)", "TV", 2011, 148)), &[(1, "Departure × And × Friends")]);
    // Season 3's folder is matched to the first season's entry, as season
    // 1's is: nothing to count or compare it by.
    let kaguya = Some((101921, "Kaguya-sama: Love is War", "TV", 2019, 12));
    l.show("Kaguya/Season 1", &[("Kaguya - 01.mkv", Some(1))], kaguya, &[]);
    let third: Vec<(String, Option<u32>)> = (1..=13).map(|n| (format!("Kaguya S3 - {n:02}.mkv"), Some(n))).collect();
    l.show("Kaguya/Season 03", &third.iter().map(|(f, n)| (f.as_str(), *n)).collect::<Vec<_>>(), kaguya, &[]);
    // One of its two episodes is there twice: no more than there are.
    l.show("Twice", &[("Twice - S01E01.mkv", Some(1)), ("Twice - S01E02.mkv", Some(2)), ("Twice - S01E02v2 [720p].mkv", Some(2))], Some((3, "Twice", "TV", 2023, 2)), &[]);
    let plans = l.plans(&free());
    let kenshin = by_title(&plans, "Rurouni Kenshin (1996)");
    assert!(!kenshin.on && kenshin.warnings.len() == 1 && kenshin.warnings[0].contains("says 2023, but AniList's “Rurouni Kenshin” is from 1996"), "{:?}", kenshin.warnings);
    let steins = by_title(&plans, "Steins;Gate 0 (2018)");
    assert!(!steins.on && steins.warnings.len() == 1 && steins.warnings[0].contains("The episode titles in “Steins;Gate 0 (2018)” don't read like AniList's for “Steins;Gate 0”"), "{:?}", steins.warnings);
    // (Its files keep their own titles: AniList's are other episodes'. The
    // special loses the doubled ".mkv".)
    let special = steins.files.iter().find(|i| i.from.contains("S00E01")).unwrap();
    assert_eq!((leaf(&special.to), special.title.as_str()), ("Valentines of Crystal Polymorphism - Steins;Gate 0 - S00E01.mkv", ""));
    assert_eq!(leaf(&steins.files[1].to), "Time Travel Paranoia - Steins;Gate 0 - S01E02.mkv");
    // (AniList's title has the year already: it isn't said twice.)
    let hunter = by_title(&plans, "Hunter x Hunter (2011)");
    assert!(hunter.on && hunter.warnings.is_empty(), "{:?}", hunter.warnings);
    assert_eq!(
        l.lines(&hunter.files),
        [
            "[Judas] Hunter x Hunter (2011) - Episodes 001-148/[Judas] Hunter x Hunter (2011) - S01E001.mkv -> Departure × And × Friends - Hunter x Hunter (2011) - S01E01.mkv",
            "[Judas] Hunter x Hunter (2011) - Episodes 001-148/[Judas] Hunter x Hunter (2011) - S01E148.mkv -> Hunter x Hunter (2011) - S01E148.mkv",
        ]
    );
    let twice = by_title(&plans, "Twice (2023)");
    assert!(twice.on && twice.warnings.is_empty() && twice.notes[0].contains("1 file in “Twice” keeps its name: a file with the new name is there already"), "{twice:?}");
    let kaguya = by_title(&plans, "Kaguya-sama - Love is War (2019)");
    assert!(kaguya.on && kaguya.warnings.is_empty(), "{:?}", kaguya.warnings);
    assert_eq!(l.lines(&kaguya.folders), ["Kaguya -> Kaguya-sama - Love is War (2019)", "Kaguya/Season 1 -> Season 01"]);
    assert_eq!((kaguya.episodes, leaf(&kaguya.files[1].to)), (14, "Kaguya-sama - Love is War - S03E01.mkv"));
}

#[test]
fn folders_that_are_not_one_season() {
    let mut l = Lib::new("mixed");
    // A folder of loose episodes of several seasons next to the seasons' own
    // folders: it keeps its name, and each file its season.
    let diaries = Some((161645, "The Apothecary Diaries", "TV", 2023, 24));
    l.show(
        "The Apothecary Diaries/New folder",
        &[("The Apothecary Diaries - S01E01 - Maomao.mkv", Some(1)), ("The Apothecary Diaries - S01E02 - Chilly Apothecary.mkv", Some(2)), ("The Apothecary Diaries - S02E19 - Festival.mkv", Some(19)), ("The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL.mkv", Some(1))],
        diaries,
        &[(1, "Maomao"), (2, "Chilly Apothecary")],
    );
    l.show("The Apothecary Diaries/The Apothecary Diaries S01 1080p Dual Audio BDRip", &[("S01E01-Maomao [6846AA97].mkv", Some(1))], diaries, &[(1, "Maomao")]);
    l.show("The Apothecary Diaries/The Apothecary Diaries S02 1080p Dual Audio WEBRip", &[("S02E01-Maomao and Maomao [F878C427].mkv", Some(1))], Some((176301, "The Apothecary Diaries Season 2", "TV", 2025, 24)), &[]);
    // One season under two names, side by side: no "- Season 1" on it.
    let firefly = Some((185660, "Firefly Wedding", "TV", 2026, 12));
    l.show("Firefly Wedding", &[("Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.mkv", Some(3))], firefly, &[]);
    l.show("Hotaru no Yomeiri", &[("[SubsPlease] Hotaru no Yomeiri - 02 (1080p) [3DE42609].mkv", Some(2))], firefly, &[]);
    // Only its second season is here: its name goes without it.
    l.show("Aoashi S2", &[("[Grp] Aoashi S2 - 01.mkv", Some(1))], Some((9, "Aoashi Season 2", "TV", 2025, 12)), &[]);
    let plans = l.plans(&free());
    let diaries = by_title(&plans, "The Apothecary Diaries (2023)");
    assert_eq!(
        l.lines(&diaries.folders),
        ["The Apothecary Diaries -> The Apothecary Diaries (2023)", "The Apothecary Diaries/The Apothecary Diaries S01 1080p Dual Audio BDRip -> Season 01", "The Apothecary Diaries/The Apothecary Diaries S02 1080p Dual Audio WEBRip -> Season 02"]
    );
    assert!(diaries.notes.iter().any(|n| n.contains("“New folder” keeps its name: it holds episodes of several seasons")), "{:?}", diaries.notes);
    let mut files = l.lines(&diaries.files);
    files.sort();
    assert_eq!(
        files,
        [
            "The Apothecary Diaries/New folder/The Apothecary Diaries - S01E01 - Maomao.mkv -> Maomao - The Apothecary Diaries - S01E01.mkv",
            "The Apothecary Diaries/New folder/The Apothecary Diaries - S01E02 - Chilly Apothecary.mkv -> Chilly Apothecary - The Apothecary Diaries - S01E02.mkv",
            "The Apothecary Diaries/New folder/The Apothecary Diaries - S02E19 - Festival.mkv -> Festival - The Apothecary Diaries - S02E19.mkv",
            "The Apothecary Diaries/New folder/The.Apothecary.Diaries.S03E01.1080p.CR.WEB-DL.mkv -> The Apothecary Diaries - S03E01.mkv",
            "The Apothecary Diaries/The Apothecary Diaries S01 1080p Dual Audio BDRip/S01E01-Maomao [6846AA97].mkv -> Maomao - The Apothecary Diaries - S01E01.mkv",
            "The Apothecary Diaries/The Apothecary Diaries S02 1080p Dual Audio WEBRip/S02E01-Maomao and Maomao [F878C427].mkv -> Maomao and Maomao - The Apothecary Diaries - S02E01.mkv",
        ]
    );
    assert!(diaries.on && diaries.warnings.is_empty(), "{:?}", diaries.warnings);
    let firefly = by_title(&plans, "Firefly Wedding (2026)");
    assert_eq!(l.lines(&firefly.folders), ["Firefly Wedding -> Firefly Wedding (2026)"]);
    assert!(firefly.notes.iter().any(|n| n.contains("“Hotaru no Yomeiri” keeps its name: another folder becomes “Firefly Wedding (2026)”")), "{:?}", firefly.notes);
    assert_eq!(l.lines(&firefly.files), ["Firefly Wedding/Firefly.Wedding.S01E03.A.Guardian.Mouse.1080p.NF.WEB-DL.mkv -> A Guardian Mouse - Firefly Wedding - S01E03.mkv", "Hotaru no Yomeiri/[SubsPlease] Hotaru no Yomeiri - 02 (1080p) [3DE42609].mkv -> Firefly Wedding - S01E02.mkv"]);
    let aoashi = by_title(&plans, "Aoashi Season 2 (2025)");
    assert_eq!(l.lines(&aoashi.files), ["Aoashi S2/[Grp] Aoashi S2 - 01.mkv -> Aoashi - S02E01.mkv"]);
}

#[test]
fn one_form_for_every_name() {
    // What was named another way before, with tags or without the show: all
    // the same afterwards.
    let mut l = Lib::new("form");
    l.show(
        "Shangri-La Frontier (2023)/Season 02",
        &[
            ("S02E26 - Half-Naked Birdman and the Gang in Golem Paradise [en-US+ja-JP] [K0NL] [AV1] [Dual Audio] [1080p].mkv", Some(26)),
            ("Shangri-La Frontier - S02E27 - The Uncompromising Gatekeeper [1080p].mkv", Some(27)),
            ("[Grp] S02E28 - Accelerating Meetings [1080p].mkv", Some(28)),
            ("Shangri-La Frontier - S02E29.mkv", Some(29)),
        ],
        Some((176508, "Shangri-La Frontier Season 2", "TV", 2024, 25)),
        &[],
    );
    let plans = l.plans(&free());
    assert_eq!(
        plans[0].files.iter().map(|i| leaf(&i.to)).collect::<Vec<_>>(),
        ["Half-Naked Birdman and the Gang in Golem Paradise - Shangri-La Frontier - S02E26.mkv", "The Uncompromising Gatekeeper - Shangri-La Frontier - S02E27.mkv", "Accelerating Meetings - Shangri-La Frontier - S02E28.mkv"]
    );
    // Loose in a library folder: the folder stays, the files are named.
    let mut l = Lib::new("loose");
    l.show("anime", &[("Even the Student Council Has Its Holes - 01 - Episode 1.mkv", Some(1)), ("Even the Student Council Has Its Holes - 02 - Episode 2.mkv", Some(2))], Some((185000, "Even the Student Council Has Its Holes!", "TV", 2026, 12)), &[]);
    let roots = vec![l.path("anime")];
    let plans = plan(&l.series(&roots), &l.shows, &roots, &free());
    assert!(plans[0].folders.is_empty() && plans[0].notes.iter().any(|n| n.contains("“anime” is a library folder")), "{plans:?}");
    assert_eq!(plans[0].files.iter().map(|i| (leaf(&i.to), i.title.as_str())).collect::<Vec<_>>(), [("Even the Student Council Has Its Holes! - S01E01.mkv", ""), ("Even the Student Council Has Its Holes! - S01E02.mkv", "")]);
}

/// What a plan calls the files, after the renames also: read again, nothing
/// is left to rename.
fn named(l: &mut Lib) -> Vec<String> {
    let plans = l.plans(&free());
    let names = plans.iter().flat_map(|p| p.files.iter().map(|i| leaf(&i.to).to_string())).collect();
    let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &free());
    let (done, errors) = apply(&items, NOW);
    assert!(errors.is_empty() && done == items, "{errors:?}");
    assert!(done.iter().all(|i| letters(&i.to) <= LONGEST), "{:?}", done.iter().map(|i| letters(&i.to)).max());
    l.read_again(&done);
    let again = l.plans(&free());
    assert!(again.iter().all(|p| p.idle() && p.warnings.is_empty()), "{again:#?}");
    names
}

/// The title, the show, its place.
#[test]
fn the_title_comes_first() {
    let mut l = Lib::new("first");
    l.show(
        "Bleach (2004)",
        &[("E001 - The Day I Became a Shinigami.mkv", Some(1)), ("E002.mkv", Some(2)), ("E003.mkv", Some(3)), ("E355 - Shinigami at War! New Year in Seireitei Special!.mkv", Some(355))],
        Some((269, "Bleach", "TV", 2004, 366)),
        &[(1, "The Day I Became a Shinigami"), (2, "A Shinigami's Work"), (3, "Episode 3")],
    );
    assert_eq!(named(&mut l), ["The Day I Became a Shinigami - Bleach - S01E01.mkv", "A Shinigami's Work - Bleach - S01E02.mkv", "Bleach - S01E03.mkv", "Shinigami at War! New Year in Seireitei Special! - Bleach - S01E355.mkv"]);
    // A title that AniList gets later comes in; one that's there stays, also
    // when AniList (or the other of VRV and its server) says another.
    l.shows[0].videos[2].known = Some("The Older Brother's Wish".into());
    l.shows[0].videos[1].known = Some("Something Else Entirely".into());
    let plans = l.plans(&free());
    assert_eq!(plans[0].files.iter().map(|i| leaf(&i.to)).collect::<Vec<_>>(), ["The Older Brother's Wish - Bleach - S01E03.mkv"]);

    // One that only fills a gap goes after what the file itself has, also when
    // the two read alike.
    for (spare, first) in [(false, "Bird and Rabbits VS Choir of Skeletons - Frontier - S01E01.mkv"), (true, "Bird with Rabbits vs. Skeletal Choir - Frontier - S01E01.mkv")] {
        let mut l = Lib::new(if spare { "spare" } else { "listed" });
        l.show(
            "Frontier (2023)",
            &[("Frontier - S01E01 - Bird with Rabbits vs. Skeletal Choir.mkv", Some(1)), ("Frontier - S01E02.mkv", Some(2))],
            Some((151970, "Frontier", "TV", 2023, 25)),
            &[(1, "Bird and Rabbits VS Choir of Skeletons"), (2, "Squish")],
        );
        l.shows[0].videos.iter_mut().for_each(|v| v.spare = spare);
        assert_eq!(named(&mut l), [first, "Squish - Frontier - S01E02.mkv"]);
    }

    // Titles as names can have them; one that's only the show's name isn't
    // said twice; what's the same on all files isn't a title.
    let mut l = Lib::new("odd");
    l.show(
        "K",
        &[("K - 01 - Knight.mkv", Some(1)), ("K - 02.mkv", Some(2)), ("K - 03 - Who Are You.mkv", Some(3)), ("K - 04.mkv", Some(4)), ("K - 05.mkv", Some(5))],
        Some((14467, "K", "TV", 2012, 13)),
        &[(2, "K"), (3, "Who: Are You?"), (4, "[Black] - Kitten -"), (5, "S02E09")],
    );
    l.show("Vinland", &[("Vinland - 01 - Dual Audio.mkv", Some(1)), ("Vinland - 02 - Dual Audio.mkv", Some(2)), ("Vinland - 03 - Dual Audio.mkv", Some(3))], Some((101348, "Vinland Saga", "TV", 2019, 24)), &[(3, "Troll")]);
    assert_eq!(
        named(&mut l),
        [
            "Knight - K - S01E01.mkv",
            "K - S01E02.mkv",
            "Who - Are You - K - S01E03.mkv",
            "(Black) - Kitten - K - S01E04.mkv",
            "S02E09 - K - S01E05.mkv",
            "Vinland Saga - S01E01.mkv",
            "Vinland Saga - S01E02.mkv",
            "Troll - Vinland Saga - S01E03.mkv",
        ]
    );

    // A file with two episodes says so, and gets no title of one of them.
    let mut l = Lib::new("two");
    l.show(
        "Show",
        &[("Show - S01E01-E02 - Two in One.mkv", Some(1)), ("Show - 03-04 [1080p].mkv", Some(3)), ("Show.S01E05E06.1080p.mkv", Some(5)), ("Show - 07.mkv", Some(7))],
        Some((1, "Show", "TV", 2020, 12)),
        &[(1, "One"), (3, "Three"), (5, "Five"), (7, "Seven")],
    );
    assert_eq!(named(&mut l), ["Two in One - Show - S01E01-E02.mkv", "Show - S01E03-E04.mkv", "Show - S01E05-E06.mkv", "Seven - Show - S01E07.mkv"]);
}

/// Files that were named for a show they aren't: once the match is put right,
/// so are their names.
#[test]
fn a_match_put_right_later() {
    let mut l = Lib::new("right");
    let files = [("Nohara Family - Wrong Show - S01E01.mkv", Some(1)), ("Sunny Day - Wrong Show - S01E02.mkv", Some(2)), ("Wrong Show - S01E03.mkv", Some(3))];
    l.show("Wrong Show (1999)", &files, Some((7, "The Right One", "TV", 2020, 12)), &[(1, "First"), (2, "Second"), (3, "Third")]);
    let plans = l.plans(&free());
    assert_eq!(plans[0].files.iter().map(|i| leaf(&i.to)).collect::<Vec<_>>(), ["First - The Right One - S01E01.mkv", "Second - The Right One - S01E02.mkv", "Third - The Right One - S01E03.mkv"], "{plans:?}");
    // Loose ones of another show in the folder stay theirs.
    let mut l = Lib::new("loose-titled");
    l.show("to watch", &[("Kicking Turbo Granny's Ass - DAN DA DAN - S01E04.mkv", Some(4)), ("Frieren the Slayer - Frieren - S01E09.mkv", Some(9)), ("DAN DA DAN - S01E05.mkv", Some(5))], Some((171018, "DAN DA DAN", "TV", 2024, 12)), &[]);
    let plans = l.plans(&free());
    assert!(plans[0].files.is_empty() && plans[0].notes.iter().any(|n| n.contains("1 file in “to watch” keeps its name: it is named for another show")), "{plans:?}");
}

#[test]
fn leaves_other_shows_files_alone() {
    let mut l = Lib::new("strangers");
    // A folder of loose episodes that was taken for one of the shows in it:
    // only that show's files are its to name, and the folder isn't.
    l.show(
        "to watch",
        &[("[SubsPlease] Sousou no Frieren - 05 (1080p) [ABCD1234].mkv", Some(5)), ("[Erai-raws] Dandadan - 03 [1080p].mkv", Some(3)), ("Dandadan - 04 - Kicking Turbo Granny's Ass.mkv", Some(4)), ("Bleach - 12.mkv", Some(12))],
        Some((171018, "DAN DA DAN", "TV", 2024, 12)),
        &[],
    );
    l.shows[0].original = "Dandadan".into();
    // A show's folder with one stray file: the file stays as it is.
    l.show("Claymore", &[("Claymore - 01.mkv", Some(1)), ("Claymore - 02.mkv", Some(2)), ("Claymore - 03.mkv", Some(3)), ("Other Show - 07.mkv", Some(7))], Some((1818, "Claymore", "TV", 2007, 26)), &[]);
    // Every file under a name nobody knows: the show's own, by another name.
    // And files named by the romaji title.
    l.show("Hunter x Hunter", &[("HxH - 001.mkv", Some(1)), ("HxH - 002.mkv", Some(2))], Some((11061, "Hunter x Hunter (2011)", "TV", 2011, 148)), &[]);
    l.show("Attack on Titan", &[("[Grp] Shingeki no Kyojin - 01.mkv", Some(1)), ("Attack on Titan - 02.mkv", Some(2))], Some((16498, "Attack on Titan", "TV", 2013, 25)), &[]);
    l.shows[3].original = "Shingeki no Kyojin".into();
    let plans = l.plans(&free());
    let mixed = by_title(&plans, "DAN DA DAN (2024)");
    assert!(mixed.folders.is_empty(), "{:?}", mixed.folders);
    assert_eq!(l.lines(&mixed.files), ["to watch/[Erai-raws] Dandadan - 03 [1080p].mkv -> DAN DA DAN - S01E03.mkv", "to watch/Dandadan - 04 - Kicking Turbo Granny's Ass.mkv -> Kicking Turbo Granny's Ass - DAN DA DAN - S01E04.mkv"]);
    let notes = mixed.notes.join(" | ");
    for why in ["“to watch” keeps its name: most of the files in it are named for other shows", "2 files in “to watch” keep their names: they are named for other shows"] {
        assert!(notes.contains(why), "{why} not in {notes}");
    }
    let claymore = by_title(&plans, "Claymore (2007)");
    assert_eq!((l.lines(&claymore.folders), claymore.episodes), (vec!["Claymore -> Claymore (2007)".to_string()], 3));
    assert!(claymore.notes.iter().any(|n| n.contains("1 file in “Claymore” keeps its name: it is named for another show")), "{:?}", claymore.notes);
    let hunter = by_title(&plans, "Hunter x Hunter (2011)");
    assert_eq!(l.lines(&hunter.files), ["Hunter x Hunter/HxH - 001.mkv -> Hunter x Hunter (2011) - S01E01.mkv", "Hunter x Hunter/HxH - 002.mkv -> Hunter x Hunter (2011) - S01E02.mkv"]);
    let titan = by_title(&plans, "Attack on Titan (2013)");
    assert_eq!(l.lines(&titan.files), ["Attack on Titan/[Grp] Shingeki no Kyojin - 01.mkv -> Attack on Titan - S01E01.mkv", "Attack on Titan/Attack on Titan - 02.mkv -> Attack on Titan - S01E02.mkv"]);
    assert!(hunter.notes.is_empty() && titan.notes.is_empty(), "{:?} {:?}", hunter.notes, titan.notes);
}

#[test]
fn leaves_what_is_in_use_or_taken() {
    let mut l = Lib::new("busy");
    let show = Some((1, "Show", "TV", 2020, 12));
    l.show("show", &[("Show - 01.mkv", Some(1)), ("Show - 01v2.mkv", Some(1)), ("Show - 02.mkv", Some(2)), ("Show - 03.mkv", Some(3)), ("Show - 04.mkv", Some(4)), ("Extra clip.mkv", None)], show, &[]);
    l.touch("show/Show - S01E04.mkv");
    let third = l.path("show/Show - 03.mkv");
    // A torrent has episode 3, so the folder stays, too.
    let plans = l.plans(&torrents(&[&third]));
    let notes = plans[0].notes.join(" | ");
    // Episode 2 only: 1 would be two files, 3 is in use, 4's name is taken.
    assert_eq!((l.lines(&plans[0].files), plans[0].folders.len()), (vec!["show/Show - 02.mkv -> Show - S01E02.mkv".to_string()], 0));
    for why in ["“show” keeps its name: a torrent in Downloads has files in it", "1 file in “show” keeps its name: a torrent in Downloads has them", "2 files in “show” keep their names: two would get the same name", "a file with the new name is there already", "nobody can tell which episode"] {
        assert!(notes.contains(why), "{why} not in {notes}");
    }
    // Watched: said so.
    let plans = l.plans(&watched(&[&third]));
    let notes = plans[0].notes.join(" | ");
    assert!(plans[0].folders.is_empty() && notes.contains("something in it is being watched") && notes.contains("1 file in “show” keeps its name: being watched right now"), "{notes}");
    // One that is called so already isn't worth a word.
    let mut l = Lib::new("busy-right");
    l.show("Show (2020)", &[("Show - S01E01.mkv", Some(1))], show, &[]);
    let plans = l.plans(&torrents(&[&l.path("Show (2020)/Show - S01E01.mkv")]));
    assert!(plans[0].idle() && plans[0].notes.is_empty(), "{plans:?}");
    // A folder of several shows is never renamed: each show's own folder is.
    let mut l = Lib::new("category");
    l.show("Anime/Frieren", &[("Frieren - 01.mkv", Some(1))], Some((154587, "Frieren: Beyond Journey’s End", "TV", 2023, 28)), &[]);
    l.show("Anime/Bleach", &[("Bleach - 01.mkv", Some(1))], Some((269, "Bleach", "TV", 2004, 366)), &[]);
    let plans = l.plans(&free());
    assert_eq!(l.lines(&plans[0].folders), ["Anime/Frieren -> Frieren - Beyond Journey’s End (2023)"]);
    assert_eq!(l.lines(&plans[1].folders), ["Anime/Bleach -> Bleach (2004)"]);
    // Nor a folder that only happens to hold one show ("Downloads", "Anime"):
    // the show's folder is the one named after it, or the one its "Season 1"
    // is in.
    let mut l = Lib::new("lone");
    l.show("Downloads/Frieren", &[("Frieren - 01.mkv", Some(1))], Some((154587, "Frieren: Beyond Journey’s End", "TV", 2023, 28)), &[]);
    l.show("Anime/Vinland Saga/Season 1", &[("Vinland Saga - 01.mkv", Some(1))], Some((101348, "Vinland Saga", "TV", 2019, 24)), &[]);
    l.show("[Judas] Dandadan (Seasons 1-2)/[Judas] Dandadan S1", &[("Dandadan - 01.mkv", Some(1))], Some((171018, "DAN DA DAN", "TV", 2024, 12)), &[]);
    let plans = l.plans(&free());
    assert_eq!(l.lines(&plans[0].folders), ["Downloads/Frieren -> Frieren - Beyond Journey’s End (2023)"]);
    assert_eq!(l.lines(&plans[1].folders), ["Anime/Vinland Saga -> Vinland Saga (2019)", "Anime/Vinland Saga/Season 1 -> Season 01"]);
    assert_eq!(l.lines(&plans[2].folders), ["[Judas] Dandadan (Seasons 1-2) -> DAN DA DAN (2024)", "[Judas] Dandadan (Seasons 1-2)/[Judas] Dandadan S1 -> Season 01"]);
    // A folder with a library folder (or another that has to stay) in it
    // keeps its name.
    let mut roots = l.roots();
    roots.push(l.path("Anime/Vinland Saga/Season 1"));
    let plans = plan(&l.series(&l.roots()), &l.shows, &roots, &free());
    let vinland = by_title(&plans, "Vinland Saga (2019)");
    assert!(vinland.folders.is_empty() && vinland.notes.iter().any(|n| n.contains("a library folder")), "{vinland:?}");
}

#[test]
fn renames_and_puts_back() {
    let l = library("apply");
    let before = l.tree();
    let plans = l.plans(&free());
    let data = l.root.with_extension("data");
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let (items, late) = order(&plans.iter().collect::<Vec<_>>(), &free());
    assert!(late.is_empty());
    let Outcome { done, errors } = go(&data, "4 shows".into(), items.clone(), NOW).unwrap();
    assert!(errors.is_empty() && done == items, "{errors:?}");
    let after = l.tree();
    for want in [
        "Saga of Tanya the Evil (2017)/Season 01/The Devil - Saga of Tanya the Evil - S01E01.mkv",
        "Saga of Tanya the Evil (2017)/Season 01/The Devil - Saga of Tanya the Evil - S01E01.en.ass",
        "Saga of Tanya the Evil (2017)/Season 02/Saga of Tanya the Evil - S02E01.mkv",
        "Saga of Tanya the Evil (2017)/Specials/Saga - S00E15 - Movie.mkv",
        "Saga of Tanya the Evil (2017)/Trailers/Trailer 1.mkv",
        "Call of the Night (2022) - Season 2/Call of the Night - S02E01.mkv",
        "Bleach (2004)/A Shinigami Is Born! - Bleach - E01.mkv",
        "Bleach (2004)/Bleach - Special 1 - Jump Festa 2004.mkv",
        "[Anime Time] Bleach Complete Series & Movies/Season 1 - The Substitute/Greetings - Bleach - E07.mkv",
        "[Anime Time] Bleach Complete Series & Movies/Season 13 - Zanpakuto/Byakuya - Bleach - E252.mkv",
        "Unmatched Show/Unmatched Show - 01.mkv",
    ] {
        assert!(after.contains(&want.to_string()), "{want} missing in {after:#?}");
    }
    assert_eq!(before.len(), after.len());
    // Read again under the new names, there is nothing more to rename.
    let mut again = Lib { root: l.root.clone(), shows: l.shows.clone() };
    again.read_again(&done);
    let plans = again.plans(&free());
    std::mem::forget(again);
    assert!(plans.iter().all(Plan::idle), "{:#?}", plans.iter().filter(|p| !p.idle()).collect::<Vec<_>>());
    // What's kept of the files follows: a file in a renamed folder, a folder,
    // one below it.
    let (old, new) = (l.path("Saga of Tanya The evil/Season 1/Saga - S01E01 - The Devil.mkv"), l.path("Saga of Tanya the Evil (2017)/Season 01/The Devil - Saga of Tanya the Evil - S01E01.mkv"));
    assert_eq!(moved(&done, &old).as_ref(), Some(&new));
    assert_eq!(moved(&done, &l.path("Saga of Tanya The evil/Season 2")), Some(l.path("Saga of Tanya the Evil (2017)/Season 02")));
    assert_eq!(moved(&done, &l.path("Saga of Tanya The evil/Trailers/Trailer 1.mkv")), Some(l.path("Saga of Tanya the Evil (2017)/Trailers/Trailer 1.mkv")));
    assert_eq!(moved(&done, &l.path("Unmatched Show/Unmatched Show - 01.mkv")), None);
    // So does the title that only the old name had (AniList words it
    // another way).
    let mut titles = BTreeMap::new();
    assert!(keep_titles(&mut titles, &|p| moved(&done, p), titles_of(&done)));
    assert_eq!((titles.len(), titles.get(&l.path("Bleach (2004)/A Shinigami's Work - Bleach - E02.mkv")).map(String::as_str)), (1, Some("The Work of a Shinigami")));
    // The other program finds all that by itself.
    let told = Told::read(&data);
    assert_eq!(told.now(&old).as_ref(), Some(&new));
    assert!(told.now(&new).is_none() && told.now(&l.path("Unmatched Show")).is_none() && !told.is_empty() && Told::when(&data).is_some());
    assert_eq!(told.titles().into_iter().collect::<BTreeMap<_, _>>(), titles);
    // The log, and everything back as it was.
    let log = load_log(&data);
    assert!(log.len() == 1 && log[0].what == "4 shows" && log[0].items == done && log[0].doing.is_empty() && log[0].at > 0);
    let Outcome { done: back, errors } = go_back(&data, &free(), NOW).unwrap().unwrap();
    assert!(errors.is_empty() && back.len() == done.len(), "{errors:?}");
    assert_eq!(l.tree(), before);
    assert!(load_log(&data).is_empty() && !log_path(&data).exists() && go_back(&data, &free(), NOW).unwrap().is_none());
    assert_eq!(moved(&back, &new).as_ref(), Some(&old));
    assert!(keep_titles(&mut titles, &|p| moved(&back, p), titles_of(&back)) && titles.is_empty(), "{titles:?}");
    // The other program: back where it was, or never gone.
    let told = Told::read(&data);
    assert_eq!((told.now(&new), told.now(&old), told.titles().len()), (Some(old), None, 0));
    std::fs::remove_dir_all(&data).unwrap();
}

#[test]
fn nothing_left_to_rename_afterwards() {
    // A folder as it is on disk: about as long as a path may be.
    let mut l = Lib::new("again");
    let top = "[Anime Time] Kaguya Sama - Love Is War (S01+S02+S03+OVA+PV) [BD][Dual Audio][1080p][HEVC 10bit x265][AAC][Eng Sub] [Batch] Kaguya-sama wa Kokurasetai Tensai-tachi no Renai Zunousen";
    let kaguya = Some((101921, "Kaguya-sama: Love is War", "TV", 2019, 12));
    l.show(&format!("{top}/[Anime Time] Kaguya Sama - Love Is War"), &[("[Anime Time] Kaguya Sama - Love Is War - 01.mkv", Some(1)), ("[Anime Time] Kaguya Sama - Love Is War - 11.mkv", Some(11))], kaguya, &[(1, "I Will Make You Invite Me to a Movie")]);
    l.show(&format!("{top}/[Anime Time] Kaguya Sama - Love Is War Season 02"), &[("[Anime Time] Kaguya Sama - Love Is War Season 2 - 01.mkv", Some(1))], kaguya, &[]);
    let plans = l.plans(&free());
    // The names count against the folder as it will be called.
    assert_eq!(plans[0].files.iter().map(|i| leaf(&i.to)).collect::<Vec<_>>(), ["I Will Make You Invite Me to a Movie - Kaguya-sama - Love is War - S01E01.mkv", "Kaguya-sama - Love is War - S01E11.mkv", "Kaguya-sama - Love is War - S02E01.mkv"]);
    // The folders get their names first, then the files in them.
    let (items, late) = order(&plans.iter().collect::<Vec<_>>(), &free());
    assert!(late.is_empty());
    assert_eq!(
        l.lines(&items)[..4],
        [
            format!("{top} -> Kaguya-sama - Love is War (2019)"),
            "Kaguya-sama - Love is War (2019)/[Anime Time] Kaguya Sama - Love Is War -> Season 01".to_string(),
            "Kaguya-sama - Love is War (2019)/[Anime Time] Kaguya Sama - Love Is War Season 02 -> Season 02".to_string(),
            "Kaguya-sama - Love is War (2019)/Season 01/[Anime Time] Kaguya Sama - Love Is War - 01.mkv -> I Will Make You Invite Me to a Movie - Kaguya-sama - Love is War - S01E01.mkv".to_string(),
        ]
    );
    let (done, errors) = apply(&items, NOW);
    assert!(errors.is_empty() && done == items, "{errors:?}");
    // Read again under the new names, there is nothing more to rename.
    l.read_again(&done);
    assert!(there(&l.shows[0].videos[1].path) && l.shows[0].videos[1].number == Some(11));
    let again = l.plans(&free());
    assert!(again.iter().all(|p| p.idle() && p.warnings.is_empty()), "{again:#?}");
    // A folder that can't have its new name (something has it): what is in it
    // stays exactly as it was.
    let mut l = Lib::new("blocked");
    l.show("show/Season 1", &[("Show - 01.mkv", Some(1))], Some((1, "Show", "TV", 2020, 12)), &[]);
    let before = l.tree();
    let plans = l.plans(&free());
    let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &free());
    std::fs::create_dir_all(l.path("Show (2020)/Season 1")).unwrap();
    l.touch("Show (2020)/Season 1/Show - 01.mkv");
    let (done, errors) = apply(&items, NOW);
    assert!(done.is_empty(), "{done:?}");
    assert!(errors.len() == 2 && errors[0].contains("“Show (2020)” is there already, so “show” kept its name") && errors[1].contains("2 names in that folder stayed as they were with it"), "{errors:?}");
    std::fs::remove_dir_all(l.path("Show (2020)")).unwrap();
    assert_eq!(l.tree(), before);
}

#[test]
fn names_that_are_too_long() {
    assert_eq!(cut("Show", 40).as_deref(), Some("Show"));
    // (Not in the middle of ", I Now Wander".)
    assert_eq!(cut("Reborn as a Vending Machine, I Now Wander the Dungeon", 30).as_deref(), Some("Reborn as a Vending Machine"));
    assert_eq!(cut("Reborn as a Vending Machine, I Now Wander the Dungeon", 47).as_deref(), Some("Reborn as a Vending Machine, I Now Wander"));
    assert_eq!(cut("Reborn as a Vending Machine, I Now Wander the Dungeon", 29).as_deref(), Some("Reborn as a Vending Machine"));
    assert_eq!(cut("Reborn as a Vending Machine, I Now Wander the Dungeon", 7), None);
    let magic = "Magic Repo Man - Dumped by My Party, I'll Cash In With a Cute Support Fairy to Become the Strongest!";
    assert_eq!((shorter(magic, 200).as_deref(), shorter(magic, 60).as_deref(), shorter(magic, 13)), (Some(magic), Some("Magic Repo Man"), Some("Magic Repo".to_string())));
    assert_eq!(shorter("K - Return of Kings and All of Their Friends", 30).as_deref(), Some("K - Return of Kings and All"));
    let mut l = Lib::new("long");
    let title = "I Was Kicked out of the Hero's Party and Now I Live a Quiet Life in the Countryside with a Dragon, a Princess and Far Too Many Cats";
    l.show("cats", &[("cats - 01.mkv", Some(1)), ("cats - 02.mkv", Some(2))], Some((1, title, "TV", 2020, 12)), &[]);
    let plan = &l.plans(&free())[0];
    // As much of the show's name as fits, the same on every file.
    let names: Vec<&str> = plan.files.iter().map(|i| leaf(&i.to)).collect();
    let begins = names[0].strip_suffix(" - S01E01.mkv").unwrap();
    assert!(title.starts_with(begins) && begins.len() > 8 && begins.len() < title.len() && names[1] == format!("{begins} - S01E02.mkv"), "{names:?}");
    let (items, _) = order(&[plan], &free());
    let (done, errors) = apply(&items, NOW);
    assert!(errors.is_empty() && done.iter().all(|i| letters(&i.to) <= LONGEST && there(&i.to) || i.folder), "{errors:?}");
    // With titles: the show's name makes room for them, both end at a word,
    // and a subtitle file with a long ending fits, too.
    let mut l = Lib::new("long-titles");
    let title = "I Was Kicked out of the Hero's Party and Now Live Quietly with a Dragon";
    let said = "The Day the Dragon, the Princess and Every Single One of the Cats Went to the Sea Together and Nobody Remembered to Bring the Lunch That I Had Made for All of Us";
    l.show("cats", &[("cats - 01.mkv", Some(1)), ("cats - 02 - Short.mkv", Some(2)), ("cats - 03.mkv", Some(3))], Some((1, title, "TV", 2020, 12)), &[(1, said)]);
    l.touch("cats/cats - 01.en.forced.ass");
    let names = named(&mut l);
    let (first, rest) = names[0].split_once(" - I Was").unwrap_or_else(|| panic!("{names:?}"));
    let show = format!("I Was{}", rest.strip_suffix(" - S01E01.mkv").unwrap());
    assert!(said.starts_with(first) && letters(first) >= 25 && title.starts_with(&show) && letters(&show) > 20, "{names:?}");
    assert_eq!(names[1..], [format!("{first} - {show} - S01E01.en.forced.ass"), format!("Short - {show} - S01E02.mkv"), format!("{show} - S01E03.mkv")]);
}

#[test]
fn leaves_what_came_into_use() {
    let mut l = Lib::new("late");
    l.show("show", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], Some((1, "Show", "TV", 2020, 12)), &[]);
    let plans = l.plans(&free());
    // Episode 2 was opened after the plan was made: it and the folder it is
    // in keep their names.
    let (items, late) = order(&plans.iter().collect::<Vec<_>>(), &watched(&[&l.path("show/Show - 02.mkv")]));
    let (done, errors) = apply(&items, NOW);
    assert_eq!(l.lines(&done), ["show/Show - 01.mkv -> Show - S01E01.mkv"]);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(late.len() == 2 && late[0].contains("“show” kept its name: something in it is being watched") && late[1].contains("“Show - 02.mkv” kept its name: it's being watched"), "{late:?}");
    assert_eq!(l.tree(), ["show", "show/Show - 02.mkv", "show/Show - S01E01.mkv"]);
}

/// A program has a file open: it's waited for, and then left alone.
#[test]
#[cfg(windows)]
fn waits_for_a_file_that_is_open() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut l = Lib::new("open");
    l.show("show", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], Some((1, "Show", "TV", 2020, 12)), &[]);
    let plans = l.plans(&free());
    let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &free());
    // Read by a player that lets nobody rename it: its folder can't, either.
    let hold = |f: &str| std::fs::OpenOptions::new().read(true).share_mode(1).open(l.path(f)).unwrap();
    let held = hold("show/Show - 01.mkv");
    let t = Instant::now();
    let (done, errors) = apply(&items, Duration::from_millis(300));
    assert!(done.is_empty() && t.elapsed() >= Duration::from_millis(300) && errors[0].contains("“show” kept its name: a program has something in it open"), "{errors:?}");
    // It lets go within the time.
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        drop(held);
    });
    let (done, errors) = apply(&items, Duration::from_secs(5));
    other.join().unwrap();
    assert!(errors.is_empty() && done.len() == 3, "{errors:?}");
}

#[test]
fn sorts_out_a_rename_that_was_cut_short() {
    let mut l = Lib::new("recover");
    let show = Some((1, "Show", "TV", 2020, 12));
    l.show("show/Season 1", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], show, &[]);
    l.show("show/Season 2", &[("Show S2 - 01.mkv", Some(1))], show, &[]);
    let before = l.tree();
    let plans = l.plans(&free());
    let (items, _) = order(&plans.iter().collect::<Vec<_>>(), &free());
    // The show's folder, its two seasons' folders, then the three files.
    assert_eq!(items.len(), 3 + 3);
    assert_eq!(l.lines(&items[..2]), ["show -> Show (2020)", "Show (2020)/Season 1 -> Season 01"]);
    let batch = |doing: &str| Batch { what: "Show (2020)".into(), items: items.clone(), doing: doing.into(), at: 5 };
    // Cut short after the first two: those two happened.
    let (done, _) = apply(&items[..2], NOW);
    let mut b = batch("rename");
    assert_eq!(recover(&mut b), done);
    assert_eq!((b.items.clone(), b.doing.as_str()), (done.clone(), ""));
    // With one file to go: all but that one, and what's kept of the file
    // moves with its folders.
    let (more, _) = apply(&items[2..5], NOW);
    let mut b = batch("rename");
    let happened = recover(&mut b);
    assert_eq!(happened, [done.clone(), more].concat());
    assert_eq!(moved(&happened, &l.path("show/Season 2/Show S2 - 01.mkv")), Some(l.path("Show (2020)/Season 02/Show S2 - 01.mkv")));
    // All of it, then names put back, cut short after two files: those two
    // happened, and Undo has the other four left.
    apply(&items[5..], NOW);
    assert_eq!(recover(&mut batch("rename")), items);
    let back: Vec<Item> = items.iter().rev().map(Item::back).collect();
    let (undone, _) = apply(&back[..2], NOW);
    let mut b = batch("undo");
    assert_eq!(recover(&mut b), undone);
    assert_eq!(b.items, items[..4]);
    assert_eq!(moved(&undone, &l.path("Show (2020)/Season 02/Show - S02E01.mkv")), Some(l.path("Show (2020)/Season 02/Show S2 - 01.mkv")));
    let (rest, errors, left) = undo(&b.items, &free(), NOW);
    assert!(errors.is_empty() && left.is_empty() && rest.len() == 4, "{errors:?}");
    assert_eq!(l.tree(), before);
    // Cut short after everything but the show's folder was back.
    let (all, _) = apply(&items, NOW);
    assert_eq!(all, items);
    let (undone, _) = apply(&back[..5], NOW);
    let mut b = batch("undo");
    assert_eq!(recover(&mut b), undone);
    assert_eq!(b.items, items[..1]);
    assert!(undo(&b.items, &free(), NOW).2.is_empty());
    assert_eq!(l.tree(), before);
    // Nothing was going on: nothing to sort out.
    let mut b = batch("");
    assert!(recover(&mut b).is_empty() && b.items == items);
    // The same by the log, as the next start finds it; the other program is
    // told, too.
    let data = l.root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    save_log(&data, &[batch("rename")]).unwrap();
    let (done, _) = apply(&items[..1], NOW);
    assert_eq!(sort_out(&data).as_ref(), Some(&done));
    assert!(sort_out(&data).is_none() && load_log(&data)[0].items == done);
    assert_eq!(Told::read(&data).now(&l.path("show/Season 1")), Some(l.path("Show (2020)/Season 1")));
}

#[test]
fn tells_what_is_in_use() {
    let at = |f: &str| crate::library::here(f);
    let used = InUse::new([at("E:\\Tv\\Show\\Season 1\\[Grp] Show - 05.mkv"), at("D:\\Videos\\VRV Downloads\\")], [at("E:\\Tv\\Other\\01.mkv")]);
    let of = |f: &str| used.of(&at(f));
    // The torrent's file, every folder it is in, and nothing beside them.
    for f in ["E:\\Tv\\Show\\Season 1\\[Grp] Show - 05.mkv", "E:\\Tv\\Show\\Season 1", "E:\\Tv\\Show"] {
        assert_eq!(of(f), Some(Held::Torrent), "{f}");
    }
    for f in ["E:\\Tv\\Show\\Season 1\\[Grp] Show - 04.mkv", "E:\\Tv\\Show\\Season 2", "E:\\Tv\\Show 2", "D:\\Videos\\VRV Downloads 2\\01.mkv"] {
        assert_eq!(of(f), None, "{f}");
    }
    // A folder torrents save into: itself, what is in it, what it is in.
    for f in ["D:\\Videos\\VRV Downloads", "D:\\Videos\\VRV Downloads\\Show\\01.mkv", "D:\\Videos"] {
        assert_eq!(of(f), Some(Held::Torrent), "{f}");
    }
    assert_eq!((of("E:\\Tv\\Other"), of("E:\\Tv")), (Some(Held::Open), Some(Held::Open)));
}

#[test]
fn puts_back_what_it_can() {
    let mut l = Lib::new("undo");
    let show = Some((1, "Show", "TV", 2020, 12));
    l.show("show/Season 1", &[("Show - 01.mkv", Some(1)), ("Show - 02.mkv", Some(2))], show, &[]);
    l.show("show/Season 2", &[("Show S2 - 01.mkv", Some(1))], show, &[]);
    l.show("second", &[("Second - 01.mkv", Some(1))], Some((2, "Second", "TV", 2021, 12)), &[]);
    let before = l.tree();
    let plans = l.plans(&free());
    let (done, errors) = apply(&order(&plans.iter().collect::<Vec<_>>(), &free()).0, NOW);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(done.len(), 3 + 3 + 1 + 1);
    // An episode of the show is playing now, and the second show's episode
    // was renamed by hand.
    std::fs::rename(l.path("Second (2021)/Second - S01E01.mkv"), l.path("Second (2021)/Mine.mkv")).unwrap();
    let (back, errors, left) = undo(&done, &watched(&[&l.path("Show (2020)/Season 01/Show - S01E02.mkv")]), NOW);
    // The episode keeps its new name, and so do the two folders it is in;
    // everything else is back, and there was nothing to put back for the file
    // renamed by hand.
    let mut names = l.lines(&back);
    names.sort();
    assert_eq!(names, ["Second (2021) -> second", "Show (2020)/Season 01/Show - S01E01.mkv -> Show - 01.mkv", "Show (2020)/Season 02 -> Season 2", "Show (2020)/Season 02/Show - S02E01.mkv -> Show S2 - 01.mkv"]);
    assert_eq!(l.lines(&left), ["show -> Show (2020)", "Show (2020)/Season 1 -> Season 01", "Show (2020)/Season 01/Show - 02.mkv -> Show - S01E02.mkv"]);
    let said = errors.join(" | ");
    for why in ["“Show - S01E02.mkv” keeps its name for now: it's being watched", "2 folders with it in them keep their names until then", "1 file or folder isn't where the rename left it"] {
        assert!(said.contains(why), "{why} not in {said}");
    }
    // Stopped: the rest goes back.
    let (back, errors, left) = undo(&left, &free(), NOW);
    assert!(errors.is_empty() && left.is_empty() && back.len() == 3, "{errors:?}");
    std::fs::rename(l.path("second/Mine.mkv"), l.path("second/Second - 01.mkv")).unwrap();
    assert_eq!(l.tree(), before);
}

#[test]
fn where_something_is_after_several_renamings() {
    let at = |f: &str| crate::library::here(f);
    let folder = |a: &str, b: &str| Item { from: at(a), to: at(b), folder: true, ..Item::default() };
    let file = |a: &str, b: &str| Item { from: at(a), to: at(b), ..Item::default() };
    // One goes where another one was; a file is renamed twice in a row.
    let steps = Steps::of(&[file("T:\\2.mkv", "T:\\3.mkv"), file("T:\\1.mkv", "T:\\2.mkv"), file("T:\\3.mkv", "T:\\4.mkv"), folder("T:\\a", "T:\\b"), file("T:\\b\\x.mkv", "T:\\b\\y.mkv")]);
    let now = |f: &str| steps.now(&at(f));
    assert_eq!((now("T:\\2.mkv"), now("T:\\1.mkv")), (Some(at("T:\\4.mkv")), Some(at("T:\\2.mkv"))));
    assert_eq!((now("T:\\a\\x.mkv"), now("T:\\a\\z.mkv"), now("U:\\5.mkv")), (Some(at("T:\\b\\y.mkv")), Some(at("T:\\b\\z.mkv")), None));
    // What's kept by a path: of two for one file the better one stays.
    let mut m: BTreeMap<String, u32> = [(at("T:\\a\\x.mkv"), 5), (at("T:\\b\\y.mkv"), 7), (at("T:\\c"), 1)].into();
    assert!(rekey(&mut m, &|p| steps.now(p), &|new, had| new > had));
    assert_eq!(m, [(at("T:\\b\\y.mkv"), 7), (at("T:\\c"), 1)].into());
    assert!(!rekey(&mut m, &|p| steps.now(p), &|_, _| true));
}
