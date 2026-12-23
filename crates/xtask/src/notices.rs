//! Whose work is in VRV: every library in its programs, with the texts its
//! authors ask to be kept. Made with each package from what cargo really
//! builds, so nothing is forgotten when a library comes or goes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::Result;

struct Part {
    name: String,
    version: String,
    licence: String,
    home: String,
    authors: String,
    dir: PathBuf,
    /// Its source lies beside VRV's: a changed copy, or an unchanged one.
    here: bool,
}

/// What the programs are made of, as cargo says: without what only tests or
/// the build need.
fn parts(app: &Path, programs: &[&str]) -> Result<Vec<Part>> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo).current_dir(app).args(["metadata", "--offline", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"]).output().map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata: {}", String::from_utf8_lossy(&out.stderr)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let by_id = |v: &Value| list(v).into_iter().map(|p| (text(&p["id"]), p)).collect::<BTreeMap<String, Value>>();
    let (packages, nodes) = (by_id(&v["packages"]), by_id(&v["resolve"]["nodes"]));
    let mut open: Vec<String> = packages.iter().filter(|(_, p)| programs.contains(&text(&p["name"]).as_str())).map(|(id, _)| id.clone()).collect();
    if open.len() != programs.len() {
        return Err(format!("not all of {programs:?} are in the workspace"));
    }
    let mut had = BTreeSet::new();
    while let Some(id) = open.pop() {
        if had.insert(id.clone()) {
            // The kind is null for what goes into the program.
            let into = |d: &Value| list(&d["dep_kinds"]).iter().any(|k| k["kind"].is_null());
            open.extend(list(&nodes[&id]["deps"]).iter().filter(|d| into(d)).map(|d| text(&d["pkg"])));
        }
    }
    let part = |p: &Value| {
        let manifest = text(&p["manifest_path"]);
        let here = p["source"].is_null();
        // VRV's own have no source, but for the copies of others' work.
        if here && !manifest.contains("third_party") && !manifest.contains("third-party") {
            return None;
        }
        let authors = list(&p["authors"]).iter().map(|a| text(a).split(" <").next().unwrap_or_default().to_string()).collect::<Vec<_>>().join(", ");
        Some(Part { name: text(&p["name"]), version: text(&p["version"]), licence: text(&p["license"]), home: text(&p["repository"]), authors, dir: Path::new(&manifest).parent()?.into(), here })
    };
    Ok(had.iter().filter_map(|id| part(&packages[id])).collect())
}

/// The licence texts in a folder.
fn texts(dir: &Path) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.retain(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        p.is_file() && ["licen", "copying", "unlicense", "notice", "copyright"].iter().any(|w| n.starts_with(w))
    });
    files.sort();
    files.iter().filter_map(|f| std::fs::read(f).ok()).map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n").trim().to_string()).filter(|t| !t.is_empty()).collect()
}

fn chapter(name: &str, text: &str) -> String {
    format!("{}\n{name}\n\n{text}\n\n", "=".repeat(78))
}

/// GPL and the like would ask for VRV's own source: they mustn't be in it,
/// unless another licence can be chosen.
fn unwanted(licence: &str) -> bool {
    licence.is_empty() || !licence.contains(" OR ") && ["GPL", "SSPL", "BUSL", "CC-BY-NC"].iter().any(|w| licence.contains(w))
}

/// THIRD-PARTY.txt for `programs`.
pub fn text(app: &Path, programs: &[&str]) -> Result<String> {
    let mut all = parts(app, programs)?;
    all.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let odd: BTreeSet<String> = all.iter().filter(|p| unwanted(&p.licence)).map(|p| format!("{} ({})", p.name, p.licence)).collect();
    if !odd.is_empty() {
        return Err(format!("look at these licences first: {odd:?}"));
    }
    let (mut list, mut bare) = (String::new(), Vec::new());
    // Many have the very same text: it's written once, with all it's for.
    let mut by_text: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &all {
        let (name, found) = (format!("{} {}", p.name, p.version), texts(&p.dir));
        // Some leave the text out of their package: then who made it is said
        // here, and the licence's words are among the texts of the others.
        let by = if found.is_empty() && !p.authors.is_empty() { format!(", by {}", p.authors) } else { String::new() };
        let home = if p.home.is_empty() { String::new() } else { format!(", {}", p.home) };
        // Slint lets one choose; this is the one VRV uses.
        let licence = if p.licence.contains("LicenseRef-Slint-Royalty-free-2.0") { "Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0" } else { &p.licence };
        list += &format!("{name}: {licence}{by}{home}{}\n", if p.here { " (a copy beside VRV's source)" } else { "" });
        if found.is_empty() {
            bare.push(name.clone());
        }
        found.into_iter().for_each(|t| by_text.entry(t).or_default().push(name.clone()));
    }
    let mut out = format!(
        "VRV (REBORN MP) contains the work of others. These are the {} libraries in its\nprograms, their licences and where they come from; the texts follow. The media\nserver and FFmpeg beside it have lists of their own, in server\\licenses.\n\nThose under MPL-2.0 are used unchanged: their source is at the address given and\non https://crates.io.\n\n{list}\n",
        all.len()
    );
    for (t, who) in &by_text {
        out += &chapter(&who.join(", "), t);
    }
    // What comes inside a library, or leaves its text out.
    let mut more: Vec<PathBuf> = std::fs::read_dir(app.join(r"third_party\licenses")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    more.sort();
    for f in more {
        let t = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        out += &chapter(&f.file_stem().unwrap_or_default().to_string_lossy(), t.replace("\r\n", "\n").trim());
    }
    eprintln!("licences: {} libraries, {} texts; without a text of their own: {}", all.len(), by_text.len(), if bare.is_empty() { "none".into() } else { bare.join(", ") });
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_may_be_in_vrv() {
        for good in ["MIT", "MIT OR Apache-2.0", "MPL-2.0", "GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0", "(MIT OR Apache-2.0) AND Unicode-3.0"] {
            assert!(!super::unwanted(good), "{good}");
        }
        for bad in ["", "GPL-3.0-only", "LGPL-2.1-or-later", "GPL-2.0-only WITH Classpath-exception-2.0"] {
            assert!(super::unwanted(bad), "{bad}");
        }
    }

    /// The real list. It only reads what cargo has on this PC.
    #[test]
    fn everything_in_it_is_allowed() {
        let app = crate::util::app_dir();
        let t = super::text(&app, &["vrv"]).unwrap();
        for name in ["slint 1.", "librqbit 9.", "symphonia", "rav1d", "truehd", "Lua-MIT"] {
            assert!(t.contains(name), "{name}");
        }
        assert!(!t.contains("eyra"));
    }
}
