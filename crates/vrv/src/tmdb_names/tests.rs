use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::*;

/// 2026-12-22, in the afternoon.
const NOW: u64 = 1_797_950_000;

/// An episode's day and name.
type Listed = (String, String);

/// A made-up TMDB: its shows (id, name, genre, seasons), what it was asked,
/// and the pictures it gave.
#[derive(Default)]
struct Made {
    shows: Vec<(i64, String, i64, Vec<Vec<Listed>>)>,
    pictures: RefCell<Vec<String>>,
}

/// `n` days, a week apart.
fn weekly(start: &str, n: i64) -> Vec<String> {
    let first = tmdb::days(start).unwrap();
    (0..n).map(|i| meta::ymd((first + i * 7) * 86_400)).collect()
}

/// Episodes called "Lantern 1", "Lantern 2", ... on these days.
fn listed(word: &str, from: usize, days: Vec<String>) -> Vec<Listed> {
    days.into_iter().enumerate().map(|(i, d)| (d, format!("{word} {}", from + i))).collect()
}

impl Made {
    fn show(mut self, id: i64, name: &str, seasons: Vec<Vec<Listed>>) -> Made {
        self.shows.push((id, name.into(), ANIMATION, seasons));
        self
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        if let Some(q) = path.strip_prefix("search/tv?query=") {
            let q = norm(&q.split('&').next().unwrap().replace("%20", " ").replace('+', " "));
            let hit = |name: &str| norm(name).split(' ').any(|w| q.split(' ').any(|x| x == w));
            let found: Vec<Value> = self.shows.iter().filter(|s| hit(&s.1)).map(|s| json!({"id": s.0, "name": s.1, "original_name": s.1, "genre_ids": [s.2, 18]})).collect();
            return Ok(json!({ "results": found }));
        }
        let mut parts = path.split(['/', '?']);
        let id: i64 = parts.nth(1).unwrap().parse().unwrap();
        let s = self.shows.iter().find(|s| s.0 == id).ok_or(tmdb::NOT_THERE)?;
        if parts.next() != Some("season") {
            let seasons: Vec<Value> = s.3.iter().enumerate().map(|(i, e)| json!({"season_number": i + 1, "episode_count": e.len(), "air_date": e.first().map(|x| &x.0)})).collect();
            return Ok(json!({"id": id, "name": s.1, "original_name": s.1, "seasons": seasons}));
        }
        let n: usize = parts.next().unwrap().parse().unwrap();
        let episode = |(i, (d, name)): (usize, &Listed)| json!({"episode_number": i + 1, "name": name, "air_date": d, "runtime": 24, "overview": format!("What happens in {name}."), "still_path": format!("/s{n}e{}.jpg", i + 1)});
        Ok(json!({"episodes": s.3[n - 1].iter().enumerate().map(episode).collect::<Vec<_>>()}))
    }

    fn look(&self, m: &ShowMeta, have: &[u32]) -> Names {
        let dir = folder();
        let names = self.look_in(&dir, m, have);
        let _ = std::fs::remove_dir_all(&dir);
        names
    }

    fn look_in(&self, cache: &Path, m: &ShowMeta, have: &[u32]) -> Names {
        let (mut names, stills) = look(&|p| self.get(p), cache, &Ask { key: "a".into(), have: have.iter().copied().collect(), entry: m.clone() }, NOW).unwrap();
        assert_eq!(names.unfinished, !stills.is_empty());
        for s in stills {
            assert!(self.fetch(&s.url, &cache.join(&s.file)));
            names.episodes.get_mut(&s.n).unwrap().thumb = Some(s.file);
        }
        names.unfinished = false;
        names
    }

    fn fetch(&self, url: &str, to: &Path) -> bool {
        self.pictures.borrow_mut().push(url.rsplit('/').next().unwrap().into());
        std::fs::create_dir_all(to.parent().unwrap()).and_then(|()| std::fs::write(to, b"a picture")).is_ok()
    }
}

/// A folder of its own for each.
fn folder() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!("vrv-names-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}

/// AniList's entry: its episodes and their days, and no names.
fn entry(title: &str, days: &[String]) -> ShowMeta {
    ShowMeta {
        id: Some(7),
        title: title.into(),
        format: "TV".into(),
        episodes: Some(days.len() as i64),
        details_checked: true,
        fetched: NOW,
        episode_info: days.iter().zip(1..).map(|(d, n)| (n, EpisodeInfo { aired: d.clone(), ..Default::default() })).collect(),
        ..Default::default()
    }
}

fn with(m: &ShowMeta, names: Names) -> ShowMeta {
    ShowMeta { tmdb_names: Some(names), ..m.clone() }
}

fn titles(m: &ShowMeta, of: std::ops::RangeInclusive<u32>) -> Vec<String> {
    of.map(|n| m.title_at(n).cloned().unwrap_or_else(|| "-".into())).collect()
}

fn numbered(word: &str, of: std::ops::RangeInclusive<u32>) -> Vec<String> {
    of.map(|n| format!("{word} {n}")).collect()
}

#[test]
fn an_entry_is_found_by_its_name_and_its_days() {
    // Their first season is a day behind ours: it's past midnight there.
    let made = Made::default().show(9, "Night Walks", vec![listed("Lantern", 1, weekly("2022-07-08", 13)), listed("Harbor", 1, weekly("2025-07-04", 12))]);
    let m = entry("Night Walks", &weekly("2022-07-07", 13));
    let n = made.look(&m, &[1, 2]);
    assert_eq!((n.show, n.instead, n.asked, n.episodes.len()), (9, false, NOW, 13));
    let put = with(&m, n);
    assert_eq!((titles(&put, 1..=13), put.title_at(14)), (numbered("Lantern", 1..=13), None));
    // The second season is an entry of its own, and a season of its own there.
    for title in ["Night Walks Season 2", "Night Walks 2nd Season", "Night Walks II", "Night Walks: Harbor Lights"] {
        let m = entry(title, &weekly("2025-07-04", 12));
        assert_eq!(titles(&with(&m, made.look(&m, &[1])), 1..=12), numbered("Harbor", 1..=12), "{title}");
    }
}

#[test]
fn a_season_can_begin_in_the_middle_of_theirs() {
    let both = [listed("Lantern", 1, weekly("2023-10-01", 25)), listed("Lantern", 26, weekly("2024-10-13", 25))].concat();
    let made = Made::default().show(9, "Frontier Song", vec![both]);
    let m = entry("Frontier Song Season 2", &weekly("2024-10-13", 25));
    // Files numbered on from the first season are the same episodes.
    let put = with(&m, made.look(&m, &[1, 26, 27]));
    assert_eq!(titles(&put, 1..=2), ["Lantern 26", "Lantern 27"]);
    assert_eq!(titles(&put, 25..=28), ["Lantern 50", "Lantern 26", "Lantern 27", "-"]);
    assert_eq!(*made.pictures.borrow(), ["s1e26.jpg", "s1e26.jpg", "s1e27.jpg"]);
}

#[test]
fn where_the_days_mislead_the_length_tells() {
    // Two episodes on the first evening here, one a week there: by the days
    // alone every name would be one off.
    let made = Made::default().show(9, "Witch Hats", vec![listed("Lantern", 1, weekly("2026-04-06", 13))]);
    let two_at_once = [weekly("2026-04-06", 1), weekly("2026-04-06", 12)].concat();
    let m = entry("Witch Hats", &two_at_once);
    assert_eq!(titles(&with(&m, made.look(&m, &[1])), 1..=13), numbered("Lantern", 1..=13));
    // The other way round it's two there.
    let made = Made::default().show(9, "Witch Hats", vec![listed("Lantern", 1, two_at_once)]);
    let m = entry("Witch Hats", &weekly("2026-04-06", 13));
    assert_eq!(titles(&with(&m, made.look(&m, &[1])), 1..=13), numbered("Lantern", 1..=13));
    // The web is days ahead of TV; and it's a part of a season, between breaks.
    let both = [listed("Lantern", 1, weekly("2025-10-02", 12)), listed("Lantern", 13, weekly("2026-10-02", 12))].concat();
    let made = Made::default().show(9, "Gear Up", vec![both]);
    for (title, start, first) in [("Gear Up", "2025-09-27", "Lantern 1"), ("Gear Up Season 2", "2026-09-27", "Lantern 13")] {
        let m = entry(title, &weekly(start, 12));
        assert_eq!(titles(&with(&m, made.look(&m, &[1])), 1..=1), [first], "{title}");
        // Not with one episode less.
        assert_eq!(made.look(&entry(title, &weekly(start, 11)), &[1]).show, 0, "{title}");
    }
    // Three seasons there are one entry here, and the days of the later ones
    // aren't the same.
    let three = vec![listed("Lantern", 1, weekly("1996-01-10", 10)), listed("Lantern", 11, weekly("1996-04-24", 10)), listed("Lantern", 21, weekly("1996-07-10", 10)), listed("Harbor", 1, weekly("1999-01-06", 8))];
    let old = Made::default().show(9, "Old Swords", three);
    let m = entry("Old Swords", &[weekly("1996-01-10", 10), weekly("1996-04-04", 20)].concat());
    assert_eq!(titles(&with(&m, old.look(&m, &[1])), 1..=30), numbered("Lantern", 1..=30));
    // Not when the name isn't surely the show's.
    assert_eq!(made.look(&entry("Gear Up and the Lost City", &weekly("2025-09-27", 12)), &[1]).show, 0);
}

#[test]
fn an_episode_only_they_count_puts_no_name_in_the_wrong_place() {
    let all = weekly("2025-01-04", 13);
    let made = Made::default().show(9, "Quiet Rivers", vec![listed("Lantern", 1, all.clone())]);
    let without = |n: usize| all.iter().enumerate().filter(|(i, _)| *i != n - 1).map(|(_, d)| d.clone()).collect::<Vec<_>>();
    // A recap is their 11th: ours are one behind from there on.
    let m = entry("Quiet Rivers", &without(11));
    let put = with(&m, made.look(&m, &[1]));
    assert_eq!((titles(&put, 1..=10), titles(&put, 11..=12)), (numbered("Lantern", 1..=10), vec!["-".to_string(); 2]));
    // It's their 7th: half of ours don't agree, so nothing is taken.
    assert_eq!(made.look(&entry("Quiet Rivers", &without(7)), &[1]).show, 0);
    // One day that's off by itself is a slip.
    let mut ours = all.clone();
    ours[4] = "2025-02-05".into();
    let m = entry("Quiet Rivers", &ours[..12]);
    assert_eq!(titles(&with(&m, made.look(&m, &[1])), 4..=6), ["Lantern 4", "Lantern 5", "Lantern 6"]);
}

#[test]
fn another_show_on_the_same_days_is_not_it() {
    let on = || weekly("2026-10-03", 12);
    let mut made = Made::default().show(9, "Paper Moons", vec![listed("Lantern", 1, on())]).show(10, "Tin Drums", vec![listed("Harbor", 1, on())]);
    // Actors under that name.
    made.shows[1].2 = 10_765;
    assert_eq!(made.look(&entry("Tin Drums", &on()), &[1]).show, 0);
    // Nothing of that name.
    assert_eq!(made.look(&entry("Glass Rivers", &on()), &[1]).show, 0);
    // Shorts beside the show.
    let shorts = ShowMeta { format: "TV SHORT".into(), ..entry("Paper Moons: Break Time", &on()) };
    assert_eq!(made.look(&shorts, &[1]).show, 0);
    assert_eq!(made.look(&entry("Paper Moons", &on()), &[1]).show, 9);
    // Days to come are guesses: a break over New Year only we know of.
    let made = Made::default().show(9, "Paper Moons", vec![listed("Lantern", 1, weekly("2026-10-03", 24))]);
    let m = entry("Paper Moons", &[on(), weekly("2027-01-02", 12)].concat());
    assert_eq!(titles(&with(&m, made.look(&m, &[1])), 12..=12), ["Lantern 12"]);
}

#[test]
fn another_seasons_names_give_way() {
    let made = Made::default().show(9, "Night Walks", vec![listed("Lantern", 1, weekly("2022-07-07", 12)), listed("Harbor", 1, weekly("2025-07-04", 12))]);
    // AniList has the first season's names and pictures under the second.
    let mut m = entry("Night Walks Season 2", &weekly("2025-07-04", 12));
    m.episode_titles = (1..=12).map(|n| (n, format!("Lantern {n}"))).collect();
    m.episode_thumbs = (1..=12).map(|n| (n, format!("7/ep{n}.jpg"))).collect();
    // (Nothing is missing, but nobody could check them.)
    assert_eq!(need(&m, &[1, 2].into(), NOW), Some(Need::Names));
    let n = made.look(&m, &[1, 2]);
    assert!(n.instead);
    let put = with(&m, n);
    assert_eq!(titles(&put, 1..=12), numbered("Harbor", 1..=12));
    assert!(!put.fills_gap(1));
    assert_eq!((put.thumb_at(1).unwrap().as_str(), put.thumb_at(3)), ("7/tmdb-ep1.jpg", None));
    // Its own names stay, also where some of them are put in other words.
    m.episode_titles = (1..=12).map(|n| (n, if n % 2 == 0 { format!("Harbor {n}") } else { format!("The bay by night, part {n}") })).collect();
    let n = made.look(&m, &[1, 2]);
    assert!(!n.instead && n.show == 9 && n.episodes[&1].title.is_empty());
    assert_eq!(titles(&with(&m, n), 1..=2), ["The bay by night, part 1", "Harbor 2"]);
    // Kitsu's names are for that very entry: when they don't fit, it isn't
    // the place.
    for n in 1..=12 {
        m.episode_info.get_mut(&n).unwrap().title = format!("Meadow {n}");
    }
    assert_eq!(made.look(&m, &[1]).show, 0);
}

#[test]
fn only_what_is_missing_is_added() {
    let dir = folder();
    let made = Made::default().show(9, "Night Walks", vec![listed("Lantern", 1, weekly("2022-07-07", 6))]);
    let mut m = entry("Night Walks", &weekly("2022-07-07", 6));
    m.episode_titles.insert(1, "Under the Lantern 1".into());
    m.episode_thumbs.insert(1, "7/ep1.jpg".into());
    let first = m.episode_info.get_mut(&1).unwrap();
    (first.synopsis, first.length_min) = ("Kitsu's words.".into(), Some(23));
    m.episode_info.remove(&6);
    let n = made.look_in(&dir, &m, &[1, 2, 6]);
    assert!(!n.episodes.contains_key(&1));
    assert_eq!(n.episodes[&3], Extra { title: "Lantern 3".into(), synopsis: "What happens in Lantern 3.".into(), length_min: Some(24), ..Default::default() });
    let put = with(&m, n);
    assert_eq!(titles(&put, 1..=2), ["Under the Lantern 1", "Lantern 2"]);
    assert_eq!([1, 2, 7].map(|n| put.fills_gap(n)), [false, true, false]);
    let i = put.info_at(1).unwrap();
    assert_eq!((i.synopsis.as_str(), i.length_min), ("Kitsu's words.", Some(23)));
    // Nobody had the last one's day; both lists end there.
    let i = put.info_at(6).unwrap();
    assert_eq!((put.title_at(6).unwrap().as_str(), i.aired.as_str(), i.synopsis.as_str()), ("Lantern 6", "2022-08-11", "What happens in Lantern 6."));
    assert!(put.info_at(7).is_none());
    // Pictures for what's in the library only, and not again while they're new.
    assert_eq!(*made.pictures.borrow(), ["s1e2.jpg", "s1e6.jpg"]);
    assert_eq!((put.thumb_at(1).unwrap().as_str(), put.thumb_at(2).unwrap().as_str(), put.thumb_at(3)), ("7/ep1.jpg", "7/tmdb-ep2.jpg", None));
    assert!(dir.join("7").join("tmdb-ep2.jpg").is_file());
    made.look_in(&dir, &m, &[1, 2, 6]);
    assert_eq!(made.pictures.borrow().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn asked_when_something_is_missing_and_not_all_the_time() {
    let old = entry("Night Walks", &weekly("2022-07-07", 12));
    let runs = entry("Night Walks", &weekly("2026-10-03", 24));
    let asked = |m: &ShowMeta, ago: u64, episodes: &[u32]| {
        let some = |n: &u32| (*n, Extra { title: format!("Lantern {n}"), thumb: Some("7/x.jpg".into()), ..Default::default() });
        with(m, Names { asked: NOW - ago, show: 9, episodes: episodes.iter().map(some).collect(), had: [1, 2].into(), ..Default::default() })
    };
    let (one, two, three): (BTreeSet<u32>, BTreeSet<u32>, BTreeSet<u32>) = ([1].into(), [1, 2].into(), [1, 2, 3].into());
    assert_eq!(need(&old, &two, NOW), Some(Need::Names));
    // No file of it, no day known, not matched, a film, or TMDB's own.
    assert_eq!(need(&old, &BTreeSet::new(), NOW), None);
    assert_eq!(need(&ShowMeta { episode_info: BTreeMap::new(), ..old.clone() }, &one, NOW), None);
    assert_eq!(need(&ShowMeta { not_found: true, ..old.clone() }, &one, NOW), None);
    assert_eq!(need(&ShowMeta { format: "MOVIE".into(), ..old.clone() }, &one, NOW), None);
    assert_eq!(need(&ShowMeta { source: Source::Tmdb, ..old.clone() }, &one, NOW), None);
    // Everything's there: again after a month.
    assert_eq!(need(&asked(&old, 29 * DAY, &[1, 2]), &two, NOW), None);
    assert_eq!(need(&asked(&old, 31 * DAY, &[1, 2]), &two, NOW), Some(Need::Names));
    // Something isn't: after two days while the show runs, else after a month.
    assert_eq!(need(&asked(&old, 3 * DAY, &[1]), &two, NOW), None);
    assert_eq!(need(&asked(&runs, DAY, &[1]), &two, NOW), None);
    assert_eq!(need(&asked(&runs, 3 * DAY, &[1]), &two, NOW), Some(Need::Names));
    // Its days are read again first when they're a week old.
    let stale = ShowMeta { fetched: NOW - 8 * DAY, ..asked(&runs, 3 * DAY, &[1]) };
    assert_eq!(need(&stale, &two, NOW), Some(Need::Entry));
    // A new file: at once, but a season's download only now and then.
    assert_eq!(need(&asked(&old, 60, &[1, 2]), &three, NOW), None);
    assert_eq!(need(&asked(&old, 700, &[1, 2]), &three, NOW), Some(Need::Names));
    // The program was closed before its pictures were there.
    let mut unfinished = asked(&old, 1800, &[1, 2]);
    unfinished.tmdb_names.as_mut().unwrap().unfinished = true;
    assert_eq!(need(&unfinished, &two, NOW), None);
    assert_eq!(need(&unfinished, &two, NOW + 1801), Some(Need::Names));
    // Refresh all.
    let mut again = asked(&old, 60, &[1, 2]);
    again.tmdb_names.as_mut().unwrap().again = true;
    assert_eq!(need(&again, &two, NOW), Some(Need::Names));
}

#[test]
fn an_error_is_no_answer() {
    let get = |_: &str| Err("Couldn't reach TMDB".to_string());
    let ask = Ask { key: "a".into(), have: [1].into(), entry: entry("Night Walks", &weekly("2022-07-07", 12)) };
    assert_eq!(look(&get, &folder(), &ask, NOW), Err("Couldn't reach TMDB".into()));
}

#[test]
fn all_names_come_before_any_picture() {
    let dir = folder();
    let made = Made::default().show(9, "Long Rivers", vec![listed("Lantern", 1, weekly("2022-07-07", 50))]).show(10, "Tin Drums", vec![listed("Harbor", 1, weekly("2025-07-04", 12))]);
    let (tx, rx) = std::sync::mpsc::channel();
    let auth = Auth::from_key("0123456789abcdef0123456789abcdef").unwrap();
    let long = entry("Long Rivers", &weekly("2022-07-07", 50));
    for (key, id, entry) in [("long", 7, long.clone()), ("short", 8, entry("Tin Drums", &weekly("2025-07-04", 12))), ("none", 9, entry("Glass Moons", &weekly("2025-07-04", 12)))] {
        let have = if key == "short" { 1..=2 } else { 1..=50 };
        tx.send((Ask { key: key.into(), have: have.collect(), entry: ShowMeta { id: Some(id), ..entry } }, auth.clone())).unwrap();
    }
    drop(tx);
    let told = RefCell::new(Vec::new());
    let notify = |e: MetaEvent| match e {
        MetaEvent::Names { key, id, result } => {
            let n = result.unwrap();
            let thumbs = n.episodes.values().filter(|x| x.thumb.is_some()).count();
            told.borrow_mut().push((key, id.unwrap(), n.episodes.len(), thumbs, n.unfinished));
        }
        _ => panic!("only names"),
    };
    // One picture can't be had.
    let download = |url: &str, to: &Path| !url.ends_with("s1e3.jpg") && made.fetch(url, to);
    work(&rx, &|_, p| made.get(p), &download, &dir, &notify, &|_| {});
    let said = |key: &str, id, episodes, thumbs, unfinished| (key.to_string(), id, episodes, thumbs, unfinished);
    assert_eq!(*told.borrow(), [said("long", 7, 50, 0, true), said("short", 8, 12, 0, true), said("none", 9, 0, 0, false), said("short", 8, 12, 2, false), said("long", 7, 50, 39, true), said("long", 7, 50, 49, false)]);
    // They're there the next time.
    let (n, stills) = look(&|p| made.get(p), &dir, &Ask { key: "long".into(), have: (1..=50).collect(), entry: long }, crate::library::now()).unwrap();
    assert_eq!((n.episodes[&50].thumb.as_deref(), stills.len(), stills[0].n), (Some("7/tmdb-ep50.jpg"), 1, 3));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kept_apart_carried_over_and_deleted_in_time() {
    let dir = folder();
    let pictures = ["7/tmdb-ep1.jpg", "8/tmdb-ep3.jpg", "8/ep3.jpg"].map(|f| dir.join("meta").join(f));
    pictures.iter().for_each(|p| std::fs::create_dir_all(p.parent().unwrap()).unwrap());
    let now = crate::library::now();
    let mut store = MetaStore::load(&dir);
    let m = entry("Night Walks", &weekly("2022-07-07", 12));
    let names = Names { asked: now, show: 9, episodes: [(1, Extra { title: "Lantern 1".into(), ..Default::default() })].into(), ..Default::default() };
    store.accept("a", m.clone());
    assert!(store.take_names("a", Some(7), names.clone()));
    assert!(!store.take_names("a", Some(7), Names { asked: now - 1, ..Default::default() }));
    // Not for what the folder was before.
    assert!(!store.take_names("a", Some(8), names.clone()) && !store.take_names("b", Some(7), names.clone()));
    // AniList's entry read again keeps them; another entry has none of them.
    store.accept("a", m.clone());
    assert_eq!(titles(&store.shows["a"], 1..=2), ["Lantern 1", "-"]);
    assert_eq!(MetaStore::load(&dir).shows["a"].tmdb_names, Some(names));
    let same = store.shows["a"].clone();
    store.accept("b", same);
    store.accept("b", ShowMeta { id: Some(8), ..m });
    assert_eq!(store.shows["b"].tmdb_names, None);
    // Five months on they're gone, and the pictures with them, also those of
    // a show that isn't there any more. AniList's stay.
    pictures.iter().for_each(|p| std::fs::write(p, b"a picture").unwrap());
    assert!(!purge(&mut store, now + 149 * DAY) && pictures.iter().all(|p| p.is_file()));
    assert!(purge(&mut store, now + 151 * DAY) && store.shows["a"].tmdb_names.is_none());
    assert_eq!(pictures.map(|p| p.is_file()), [false, false, true]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_title_without_its_season() {
    for (t, want) in [
        ("Mob Psycho 100 II", "Mob Psycho 100"),
        ("Attack on Titan Final Season Part 2", "Attack on Titan"),
        ("Fruits Basket The Final Season", "Fruits Basket"),
        ("Fate/stay night: Unlimited Blade Works 2nd Season", "Fate/stay night: Unlimited Blade Works"),
        ("Assassination Classroom Second Season", "Assassination Classroom"),
        ("Dr. STONE SCIENCE FUTURE Cour 2", "Dr. STONE SCIENCE FUTURE"),
        ("Bungo Stray Dogs 2", "Bungo Stray Dogs"),
        ("The Devil is a Part-Timer!", "The Devil is a Part-Timer!"),
        ("Zom 100: Bucket List of the Dead", "Zom 100: Bucket List of the Dead"),
        ("Season", "Season"),
        ("", ""),
    ] {
        assert_eq!(without_season(t), want);
    }
    assert_eq!((without_brackets("Little Witch Academia (TV)"), without_brackets("Ranma1/2 (2024) (TV)"), without_brackets("(500) Days")), ("Little Witch Academia", "Ranma1/2", "(500) Days"));
    let m = ShowMeta { title: "Sword Art Online: Alicization (2018) Season 2".into(), romaji: "Sword Art Online: Alicization".into(), ..Default::default() };
    let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(names_of(&m), (strings(&["Sword Art Online: Alicization", "Sword Art Online: Alicization (2018) Season 2"]), strings(&["Sword Art Online"])));
}

/// The rules on many real entries, with TMDB's answers (network; the key from
/// a file, never printed). VRV_TEST_ENTRIES: a file of entries (JSON: id,
/// title, romaji, format, episodes, days, names, kitsu, length);
/// VRV_TEST_TMDB_CACHE: a folder for the answers. Prints one line each:
/// cargo test live_names -- --ignored --nocapture
#[test]
#[ignore]
fn live_names() {
    let path = |v: &str| PathBuf::from(std::env::var_os(v).unwrap_or_else(|| panic!("{v} isn't set")));
    let key = std::fs::read_to_string(path("VRV_TEST_TMDB_KEY_FILE")).unwrap();
    let auth = Auth::from_key(key.lines().next().unwrap()).expect("a key");
    let cache = path("VRV_TEST_TMDB_CACHE");
    let entries: Vec<Value> = serde_json::from_slice(&std::fs::read(path("VRV_TEST_ENTRIES")).unwrap()).unwrap();
    let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(20)).build();
    let get = |p: &str| -> Result<Value, String> {
        let f = cache.join(format!("rs-{:x}.json", p.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))));
        if let Some(v) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            return Ok(v);
        }
        let v = tmdb::get(&agent, &auth, p)?;
        let _ = std::fs::write(&f, v.to_string());
        Ok(v)
    };
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let map = |v: &Value| -> BTreeMap<u32, String> { v.as_object().into_iter().flatten().filter_map(|(k, x)| Some((k.parse().ok()?, x.as_str()?.to_string()))).collect() };
    let one = |e: &Value| {
        let (aired, kitsu, length) = (map(&e["days"]), map(&e["kitsu"]), e["length"].as_u64().map(|n| n as u32));
        let numbers: BTreeSet<u32> = aired.keys().chain(kitsu.keys()).copied().collect();
        let info = |n: &u32| EpisodeInfo { aired: aired.get(n).cloned().unwrap_or_default(), title: kitsu.get(n).cloned().unwrap_or_default(), length_min: length, ..Default::default() };
        let m = ShowMeta {
            id: e["id"].as_i64(),
            title: text(e, "title"),
            romaji: text(e, "romaji"),
            format: text(e, "format"),
            episodes: e["episodes"].as_i64(),
            details_checked: true,
            episode_titles: map(&e["names"]),
            episode_info: numbers.iter().map(|n| (*n, info(n))).collect(),
            ..Default::default()
        };
        if matches!(m.format.as_str(), "MOVIE" | "MUSIC") {
            return (m, Names::default());
        }
        let ask = Ask { key: String::new(), have: BTreeSet::new(), entry: m.clone() };
        (m, look(&get, &cache, &ask, NOW).unwrap_or_else(|e| panic!("{e}")).0)
    };
    // Six at a time: TMDB allows about forty requests a second.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let Some(e) = entries.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let r = one(e);
                    done.lock().unwrap().push(r);
                }
            });
        }
    });
    let done = done.into_inner().unwrap();
    let new = |n: &Names| n.episodes.values().filter(|x| !x.title.is_empty()).count();
    for (m, n) in &done {
        let put = with(m, n.clone());
        println!("LINE\t{}\t{}\t{}\t{}\t{}\t{}", m.id.unwrap_or(0), n.show, n.instead, new(n), put.title_at(1).map_or("-", |t| t.as_str()), m.title);
    }
    let (found, instead) = (done.iter().filter(|x| x.1.show != 0).count(), done.iter().filter(|x| x.1.instead).count());
    println!("{} entries: {found} found, {instead} with another season's names, {} names", done.len(), done.iter().map(|x| new(&x.1)).sum::<usize>());
}
