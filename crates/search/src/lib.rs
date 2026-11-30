//! Search plugins: Lua scripts you add to VRV's plugins folder. VRV ships
//! none (see the README); a plugin searches a site and returns torrents.
//!
//! A plugin is a Lua module that returns a table `M` with
//!   M.search(what, category) -> list of results
//! where `what` is the search text, already URL-encoded (spaces as %20, as
//! qBittorrent's search plugins get it) and `category` one of the keys of
//! M.supported_categories (or "all"). A result is a table with
//!   name, link (magnet or .torrent URL), size ("1.4 GiB" or bytes), seeds,
//!   leech, pub_date (Unix time), desc_link (the result's page)
//! Optional: M.name (shown in VRV), M.supported_categories.
//!
//! VRV's side: plugins run in Lua 5.4 without the io, os and package
//! libraries (no files, no programs, no native modules) and with limits on
//! memory and time. Web pages come only through `vrv.fetch(url)`, which VRV
//! sends over the torrents' network (the VPN when one is chosen). Before a
//! search VRV sets M.fetch to it, M.pretty_printer to nothing and
//! M.max_pages to 2 where the plugin has them, so qBittorrent-style plugins
//! ported to Lua run unchanged.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

/// Pages one search may fetch, and the most it may read of each.
pub const MAX_FETCHES: u32 = 20;
pub const MAX_PAGE: usize = 4 << 20;
const MEMORY: usize = 64 << 20;
const TIME: Duration = Duration::from_secs(60);

/// The fetch VRV gives plugins: GET a URL, return the body as text.
pub type Fetch = Arc<dyn Fn(&str) -> Result<String> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub path: PathBuf,
    /// M.name, else the file name.
    pub name: String,
    /// The keys of M.supported_categories ("anime", "all", ...), sorted;
    /// empty when the plugin doesn't say.
    pub categories: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub name: String,
    pub link: String,
    /// As the site shows it ("1.4 GiB").
    pub size: String,
    pub bytes: u64,
    pub seeds: i64,
    pub leech: i64,
    /// Unix time, or -1.
    pub date: i64,
    /// The result's page on the site.
    pub page: String,
}

/// A fresh, sandboxed Lua state with `vrv.fetch`.
fn sandbox(fetch: Option<Fetch>, deadline: Instant) -> Result<Lua> {
    let libs = StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
    let lua = Lua::new_with(libs, LuaOptions::default()).context("start Lua")?;
    let _ = lua.set_memory_limit(MEMORY);
    let g = lua.globals();
    // The base library's file functions.
    for name in ["dofile", "loadfile"] {
        g.set(name, Value::Nil)?;
    }
    g.set("print", lua.create_function(|_, _: mlua::MultiValue| Ok(()))?)?;
    let vrv = lua.create_table()?;
    let fetches = Arc::new(AtomicU32::new(0));
    let fetch_fn = lua.create_function(move |_, url: String| {
        let Some(fetch) = &fetch else {
            return Err(mlua::Error::runtime("vrv.fetch is only available during a search"));
        };
        if fetches.fetch_add(1, Ordering::Relaxed) >= MAX_FETCHES {
            return Err(mlua::Error::runtime(format!("a search may fetch at most {MAX_FETCHES} pages")));
        }
        fetch(&url).map_err(|e| mlua::Error::runtime(format!("{e:#}")))
    })?;
    vrv.set("fetch", fetch_fn)?;
    vrv.set("version", env!("CARGO_PKG_VERSION"))?;
    g.set("vrv", vrv)?;
    lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |_, _| {
        if Instant::now() >= deadline { Err(mlua::Error::runtime("the plugin took too long")) } else { Ok(VmState::Continue) }
    })?;
    Ok(lua)
}

/// Runs a plugin file and returns its module table.
fn load(lua: &Lua, path: &Path) -> Result<Table> {
    let source = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    lua.load(source.as_str()).set_name(format!("@{name}")).eval::<Table>().with_context(|| format!("{name} didn't load"))
}

/// The plugins in `dir` (*.lua). One that fails to load is skipped, with why.
pub fn plugins(dir: &Path) -> (Vec<Plugin>, Vec<String>) {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    let Ok(entries) = std::fs::read_dir(dir) else { return (out, errors) };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua"))).collect();
    files.sort();
    for path in files {
        match describe(&path) {
            Ok(p) => out.push(p),
            Err(e) => errors.push(format!("{e:#}")),
        }
    }
    (out, errors)
}

fn describe(path: &Path) -> Result<Plugin> {
    let lua = sandbox(None, Instant::now() + Duration::from_secs(5))?;
    let m = load(&lua, path)?;
    if !matches!(m.get::<Value>("search")?, Value::Function(_)) {
        bail!("{} has no search function", path.display());
    }
    let file = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match m.get::<Value>("name")? {
        Value::String(s) => s.to_str()?.to_string(),
        _ => file,
    };
    let mut categories = Vec::new();
    if let Value::Table(t) = m.get::<Value>("supported_categories")? {
        for pair in t.pairs::<String, Value>() {
            categories.push(pair?.0);
        }
    }
    categories.sort();
    Ok(Plugin { path: path.to_path_buf(), name, categories })
}

/// Searches with a plugin. `query` is plain text (VRV encodes it).
pub fn search(plugin: &Plugin, query: &str, category: &str, fetch: Fetch) -> Result<Vec<Hit>> {
    search_within(plugin, query, category, fetch, TIME)
}

fn search_within(plugin: &Plugin, query: &str, category: &str, fetch: Fetch, time: Duration) -> Result<Vec<Hit>> {
    let lua = sandbox(Some(fetch), Instant::now() + time)?;
    let m = load(&lua, &plugin.path)?;
    let vrv: Table = lua.globals().get("vrv")?;
    m.set("fetch", vrv.get::<Function>("fetch")?)?;
    m.set("pretty_printer", lua.create_function(|_, _: mlua::MultiValue| Ok(()))?)?;
    if !matches!(m.get::<Value>("max_pages")?, Value::Nil) {
        m.set("max_pages", 2)?;
    }
    let search: Function = m.get("search").context("the plugin has no search function")?;
    let results: Value = search.call((encode(query), category.to_string())).map_err(|e| anyhow::anyhow!("{} failed: {e}", plugin.name))?;
    let Value::Table(list) = results else { bail!("{} returned no list of results", plugin.name) };
    let mut hits = Vec::new();
    for v in list.sequence_values::<Value>() {
        let Value::Table(t) = v? else { continue };
        let text = |k: &str| -> String {
            match t.get::<Value>(k) {
                Ok(Value::String(s)) => s.to_str().map(|s| s.to_string()).unwrap_or_default(),
                Ok(Value::Integer(i)) => i.to_string(),
                Ok(Value::Number(n)) => format!("{n:.0}"),
                _ => String::new(),
            }
        };
        let num = |k: &str| -> i64 {
            match t.get::<Value>(k) {
                Ok(Value::Integer(i)) => i,
                Ok(Value::Number(n)) => n as i64,
                Ok(Value::String(s)) => s.to_str().ok().and_then(|s| s.trim().parse().ok()).unwrap_or(-1),
                _ => -1,
            }
        };
        let (name, link) = (text("name"), text("link"));
        if name.is_empty() || !(link.starts_with("magnet:") || link.starts_with("http://") || link.starts_with("https://")) {
            continue;
        }
        let size = text("size");
        hits.push(Hit { bytes: size_bytes(&size), name, link, size, seeds: num("seeds"), leech: num("leech"), date: num("pub_date"), page: text("desc_link") });
    }
    Ok(hits)
}

/// Percent-encodes search text; spaces become %20.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.trim().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// "1.4 GiB", "700 MB", "1234" -> bytes (0 when unknown).
pub fn size_bytes(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(s.len());
    let Ok(n) = s[..split].replace(',', "").parse::<f64>() else { return 0 };
    let unit = s[split..].trim().chars().next().map(|c| c.to_ascii_uppercase());
    let exp = match unit {
        Some('K') => 10,
        Some('M') => 20,
        Some('G') => 30,
        Some('T') => 40,
        _ => 0,
    };
    (n * 2f64.powi(exp)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, src: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, src).unwrap();
        p
    }

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vrv-search-{tag}-{}", std::process::id()))
    }

    const DEMO: &str = r#"
        local M = { name = "Demo", supported_categories = { all = "0", anime = "1" } }
        function M.fetch(url) error("not replaced") end
        function M.pretty_printer(hit) io.write("no io here") end
        function M.search(what, cat)
            local body = M.fetch("https://demo.example/?q=" .. what .. "&c=" .. cat)
            M.pretty_printer({})
            return {
                { name = "Show - 01", link = "magnet:?xt=urn:btih:aa", size = "1.4 GiB", seeds = 12, leech = 3, pub_date = 1700000000, desc_link = body },
                { name = "no link", link = "" },
            }
        end
        return M
    "#;

    #[test]
    fn runs_a_plugin_with_vrvs_fetch() {
        let dir = tmp("demo");
        let p = write(&dir, "demo.lua", DEMO);
        let (list, errors) = plugins(&dir);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(list, vec![Plugin { path: p, name: "Demo".into(), categories: vec!["all".into(), "anime".into()] }]);
        let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let fetch: Fetch = Arc::new(move |url: &str| {
            seen.lock().unwrap().push(url.to_string());
            Ok("page".to_string())
        });
        let hits = search(&list[0], "sousou no frieren", "anime", fetch).unwrap();
        assert_eq!(asked.lock().unwrap().as_slice(), ["https://demo.example/?q=sousou%20no%20frieren&c=anime"]);
        assert_eq!(hits.len(), 1, "the result without a link is dropped");
        let h = &hits[0];
        assert_eq!((h.name.as_str(), h.seeds, h.leech, h.date, h.page.as_str()), ("Show - 01", 12, 3, 1700000000, "page"));
        assert_eq!(h.bytes, (1.4 * (1u64 << 30) as f64) as u64);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn plugins_cannot_touch_files_or_programs() {
        let dir = tmp("sandbox");
        for (name, body) in [
            ("io.lua", "io.open('x', 'w')"),
            ("os.lua", "os.execute('calc')"),
            ("require.lua", "require('ssl.https')"),
            ("dofile.lua", "dofile('C:/Windows/win.ini')"),
        ] {
            write(&dir, name, &format!("local M = {{}} function M.search() {body} return {{}} end return M"));
        }
        let (list, _) = plugins(&dir);
        assert_eq!(list.len(), 4);
        let fetch: Fetch = Arc::new(|_: &str| Ok(String::new()));
        for p in &list {
            let e = search(p, "x", "all", fetch.clone()).expect_err(&p.name);
            println!("{}: {e:#}", p.name);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_runaway_plugin_is_stopped() {
        let dir = tmp("loop");
        write(&dir, "loop.lua", "local M = {} function M.search() local t = {} while true do t[#t + 1] = string.rep('x', 1024) end end return M");
        let (list, _) = plugins(&dir);
        let fetch: Fetch = Arc::new(|_: &str| Ok(String::new()));
        let start = Instant::now();
        let e = search(&list[0], "x", "all", fetch).expect_err("must stop");
        println!("{e:#} after {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(70));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_busy_loop_is_stopped_on_time() {
        let dir = tmp("spin");
        write(&dir, "spin.lua", "local M = {} function M.search() local n = 0 while true do n = n + 1 end end return M");
        let (list, _) = plugins(&dir);
        let fetch: Fetch = Arc::new(|_: &str| Ok(String::new()));
        let start = Instant::now();
        let e = search_within(&list[0], "x", "all", fetch, Duration::from_secs(1)).expect_err("must stop");
        println!("{e:#} after {:?}", start.elapsed());
        assert!(format!("{e:#}").contains("took too long"));
        assert!(start.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn encodes_and_sizes() {
        assert_eq!(encode(" One Piece: 1080p "), "One%20Piece%3A%201080p");
        assert_eq!(size_bytes("1.5 MiB"), 1_572_864);
        assert_eq!(size_bytes("700 MB"), 734_003_200);
        assert_eq!(size_bytes("1234"), 1234);
        assert_eq!(size_bytes("?"), 0);
    }

    /// The nyaasi.lua plugin from your session, on a page shaped as it expects
    /// (Nyaa's result table). Run: VRV_TEST_PLUGIN=<path to nyaasi.lua>
    /// cargo test -p search nyaa_plugin -- --ignored --nocapture
    #[test]
    #[ignore]
    fn nyaa_plugin_parses_a_results_table() {
        let path = PathBuf::from(std::env::var("VRV_TEST_PLUGIN").expect("VRV_TEST_PLUGIN"));
        let p = describe(&path).unwrap();
        println!("{p:?}");
        let page = r#"<table><thead><tr><th>Category</th><th>Name</th></tr></thead><tbody>
<tr class="default">
<td><a href="/?c=1_2" title="Anime - English-translated"><img src="/static/img/icons/nyaa/1_2.png" alt="Anime - English-translated"></a></td>
<td colspan="2"><a href="/view/1001#comments" class="comments" title="2 comments"><i class="fa fa-comments-o"></i>2</a>
<a href="/view/1001" title="[Group] Show &amp; Co - 01 (1080p) [ABCD1234].mkv">[Group] Show &amp; Co - 01 (1080p) [ABCD1234].mkv</a></td>
<td class="text-center"><a href="/download/1001.torrent"><i class="fa fa-fw fa-download"></i></a>
<a href="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&amp;dn=Show&amp;tr=http%3A%2F%2Fnyaa.tracker.wf%3A7777%2Fannounce"><i class="fa fa-fw fa-magnet"></i></a></td>
<td class="text-center">1.4 GiB</td>
<td class="text-center" data-timestamp="1732900000">2024-11-29 17:06</td>
<td class="text-center">1234</td>
<td class="text-center">56</td>
<td class="text-center">7890</td>
</tr></tbody></table>"#;
        let page = page.to_string();
        let fetch: Fetch = Arc::new(move |_: &str| Ok(page.clone()));
        let hits = search(&p, "show", "anime", fetch).unwrap();
        println!("{hits:#?}");
        assert_eq!(hits.len(), 1);
        let h = &hits[0];
        assert_eq!(h.name, "[Group] Show & Co - 01 (1080p) [ABCD1234].mkv");
        assert!(h.link.starts_with("magnet:?xt=urn:btih:0123456789abcdef") && h.link.contains("&dn=Show&tr="), "{}", h.link);
        assert_eq!((h.size.as_str(), h.seeds, h.leech, h.date), ("1.4 GiB", 1234, 56, 1732900000));
        assert!(h.page.ends_with("/view/1001"), "{}", h.page);
    }
}
