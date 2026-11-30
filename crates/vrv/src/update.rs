//! Updates from the project's GitHub releases (Settings → Updates). The
//! latest release's installer is downloaded, checked against the SHA-256
//! GitHub publishes for it (the asset's digest), and run silently with
//! /WAITPID=<this VRV> /LAUNCH=1: it waits for this VRV to close, installs
//! over it (the library, settings and NVIDIA components stay) and starts VRV
//! again (packaging/update.iss).
//!
//! Privacy: GitHub sees one request for the latest release; nothing else is
//! sent.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

const API: &str = "https://api.github.com/repos/K0NL/VRV-REBORN-MP/releases/latest";
pub const RELEASES: &str = "https://github.com/K0NL/VRV-REBORN-MP/releases";
/// The installer every release carries.
pub const ASSET: &str = "VRV-REBORN-MP-Setup.exe";

/// This build's version, from `cargo xtask package --version`. None for a
/// development build, which doesn't update itself.
pub fn current() -> Option<&'static str> {
    option_env!("VRV_VERSION").filter(|v| !v.trim().is_empty())
}

/// "v2026.11.30.2" or "2026.11.30" -> [2026, 11, 30, 2].
pub fn parse_version(s: &str) -> Option<Vec<u32>> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let parts: Option<Vec<u32>> = s.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// `latest` is a newer release than `current` (2026.11.30.2 > 2026.11.30).
pub fn newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// The latest release: its version, page and installer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    /// "2026.11.30" (the tag without its v).
    pub version: String,
    pub title: String,
    pub page: String,
    pub url: String,
    pub size: u64,
    /// The installer's SHA-256, upper-case hex.
    pub sha256: String,
}

/// The release from GitHub's answer: its installer and the installer's
/// SHA-256 (the asset's digest, else the one written in the release notes).
pub fn parse_release(v: &Value) -> Result<Release, String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let tag = s("tag_name");
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if parse_version(&version).is_none() {
        return Err(format!("GitHub's latest release has an unexpected tag ({tag})"));
    }
    let asset = v
        .get("assets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|a| a.get("name").and_then(Value::as_str) == Some(ASSET))
        .ok_or_else(|| format!("Release {version} has no {ASSET}"))?;
    let url = asset.get("browser_download_url").and_then(Value::as_str).unwrap_or("").to_string();
    if !url.starts_with("https://github.com/") {
        return Err(format!("Release {version}: unexpected download address"));
    }
    let digest = asset.get("digest").and_then(Value::as_str).and_then(|d| d.strip_prefix("sha256:")).map(str::to_string);
    let sha256 = digest
        .or_else(|| notes_sha(&s("body")))
        .filter(|d| d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| format!("Release {version} lists no SHA-256 for {ASSET}, so VRV won't install it"))?
        .to_ascii_uppercase();
    Ok(Release {
        title: s("name"),
        page: s("html_url"),
        size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
        version,
        url,
        sha256,
    })
}

/// The 64-hex-digit SHA-256 in release notes ("Verify the download").
fn notes_sha(body: &str) -> Option<String> {
    body.split(|c: char| !c.is_ascii_hexdigit()).find(|w| w.len() == 64).map(str::to_string)
}

/// Asks GitHub for the latest release (on a worker thread).
pub fn check() -> Result<Release, String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent("VRV-REBORN-MP-updater").build();
    let r = agent.get(API).set("Accept", "application/vnd.github+json").set("X-GitHub-Api-Version", "2022-11-28").call();
    match r {
        Ok(r) => {
            let text = r.into_string().map_err(|e| format!("Couldn't read GitHub's answer: {e}"))?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("GitHub's answer isn't JSON: {e}"))?;
            parse_release(&v)
        }
        Err(ureq::Error::Status(404, _)) => Err("GitHub has no release of VRV yet.".into()),
        Err(ureq::Error::Status(403 | 429, _)) => Err("GitHub's limit for checks was reached; try again in an hour.".into()),
        Err(ureq::Error::Status(code, _)) => Err(format!("GitHub answered HTTP {code}.")),
        Err(e) => Err(format!("Couldn't reach GitHub: {e}")),
    }
}

/// Where installers are downloaded.
pub fn download_dir() -> PathBuf {
    std::env::temp_dir().join("VRV-REBORN-update")
}

/// Downloads the release's installer into `dir` (or reuses a finished one)
/// and checks its SHA-256.
pub fn download(r: &Release, dir: &Path, progress: nvsetup::Progress, cancel: &AtomicBool) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let to = dir.join(format!("VRV-REBORN-MP-Setup-{}.exe", r.version));
    if nvsetup::sha256(&to).is_ok_and(|h| h == r.sha256) {
        progress(r.size, r.size);
        return Ok(to);
    }
    nvsetup::download(&r.url, &to, &r.sha256, progress, cancel)?;
    Ok(to)
}

/// The installer's command line for an update: silent, waiting for this VRV
/// (`pid`) to close, then starting VRV again.
pub fn installer_args(pid: u32) -> Vec<String> {
    ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"]
        .into_iter()
        .map(String::from)
        .chain([format!("/WAITPID={pid}"), "/LAUNCH=1".to_string()])
        .collect()
}

/// Starts the installer on its own, so it outlives this VRV.
pub fn run_installer(setup: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    std::process::Command::new(setup)
        .args(installer_args(std::process::id()))
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't start the installer: {e}"))
}

/// Removes installers left from earlier updates.
pub fn clean_downloads() {
    let Ok(entries) = std::fs::read_dir(download_dir()) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("vrv-reborn-mp-setup") && (name.ends_with(".exe") || name.ends_with(".part")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Where Settings → Updates stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading(u64, u64),
    Installing,
    Failed(String),
}

#[derive(Default)]
pub struct Updater {
    pub state: State,
    pub latest: Option<Release>,
}

impl Updater {
    /// The status line and whether it is a warning.
    pub fn status(&self) -> (String, bool) {
        let v = |r: &Option<Release>| r.as_ref().map(|r| r.version.clone()).unwrap_or_default();
        match &self.state {
            State::Idle => (String::new(), false),
            State::Checking => ("Checking GitHub for a newer release…".into(), false),
            State::UpToDate => ("You have the latest release.".into(), false),
            State::Available => (format!("VRV {} is available.", v(&self.latest)), false),
            State::Downloading(done, total) if *total > 0 => (format!("Downloading VRV {}… {}%", v(&self.latest), done * 100 / total), false),
            State::Downloading(..) => (format!("Downloading VRV {}…", v(&self.latest)), false),
            State::Installing => ("Installing: VRV closes and starts again by itself.".into(), false),
            State::Failed(e) => (e.clone(), true),
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self.state, State::Checking | State::Downloading(..) | State::Installing)
    }

    /// 0..1 while downloading, else -1.
    pub fn progress(&self) -> f32 {
        match self.state {
            State::Downloading(done, total) if total > 0 => done as f32 / total as f32,
            _ => -1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The shape of GitHub's answer for v2026.11.30 (checked 2026-11-30).
    fn release() -> Value {
        json!({
            "tag_name": "v2026.11.30",
            "name": "VRV (REBORN MP) 2026.11.30: Discover, Find episodes, AI noise reduction",
            "html_url": "https://github.com/K0NL/VRV-REBORN-MP/releases/tag/v2026.11.30",
            "body": "### Verify the download\nSHA-256 of `VRV-REBORN-MP-Setup.exe`:\n`fe8a6807c725763efe1d0bf9e6906b4fb9c404661199ec03f2a4764c1ebef7ba`\n",
            "assets": [{
                "name": "VRV-REBORN-MP-Setup.exe",
                "size": 23179539,
                "browser_download_url": "https://github.com/K0NL/VRV-REBORN-MP/releases/download/v2026.11.30/VRV-REBORN-MP-Setup.exe",
                "digest": "sha256:fe8a6807c725763efe1d0bf9e6906b4fb9c404661199ec03f2a4764c1ebef7ba"
            }]
        })
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v2026.11.30.2"), Some(vec![2026, 11, 30, 2]));
        assert_eq!(parse_version("2026.11.30"), Some(vec![2026, 11, 30]));
        assert_eq!(parse_version("dev"), None);
        assert_eq!(parse_version(""), None);
        assert!(newer("v2026.11.30", "2026.11.29.4"));
        assert!(newer("v2026.11.30.2", "2026.11.30"));
        assert!(newer("v2026.12.1", "2026.11.30.9"));
        assert!(!newer("v2026.11.30", "2026.11.30"));
        assert!(!newer("v2026.11.29.4", "2026.11.30"));
        assert!(!newer("garbage", "2026.11.30"));
    }

    #[test]
    fn reads_the_release() {
        let r = parse_release(&release()).unwrap();
        assert_eq!(r.version, "2026.11.30");
        assert_eq!(r.size, 23_179_539);
        assert_eq!(r.sha256, "FE8A6807C725763EFE1D0BF9E6906B4FB9C404661199EC03F2A4764C1EBEF7BA");
        assert!(r.url.ends_with("/v2026.11.30/VRV-REBORN-MP-Setup.exe"));
        // No digest on the asset: the SHA-256 in the notes.
        let mut v = release();
        v["assets"][0].as_object_mut().unwrap().remove("digest");
        assert_eq!(parse_release(&v).unwrap().sha256, r.sha256);
        // Neither: refused.
        v["body"] = json!("no hash here");
        assert!(parse_release(&v).unwrap_err().contains("lists no SHA-256"));
        // No installer, or one somewhere other than GitHub: refused.
        let mut v = release();
        v["assets"][0]["name"] = json!("Other.zip");
        assert!(parse_release(&v).unwrap_err().contains("has no VRV-REBORN-MP-Setup.exe"));
        let mut v = release();
        v["assets"][0]["browser_download_url"] = json!("http://example.com/VRV-REBORN-MP-Setup.exe");
        assert!(parse_release(&v).unwrap_err().contains("unexpected download address"));
        let mut v = release();
        v["tag_name"] = json!("latest");
        assert!(parse_release(&v).is_err());
    }

    #[test]
    fn installer_command_line() {
        assert_eq!(installer_args(4321), ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/WAITPID=4321", "/LAUNCH=1"]);
    }

    #[test]
    fn status_lines() {
        let mut u = Updater { latest: Some(parse_release(&release()).unwrap()), ..Default::default() };
        u.state = State::Available;
        assert_eq!(u.status(), ("VRV 2026.11.30 is available.".to_string(), false));
        u.state = State::Downloading(50, 200);
        assert_eq!(u.status().0, "Downloading VRV 2026.11.30… 25%");
        assert!(u.busy() && (u.progress() - 0.25).abs() < 1e-6);
        u.state = State::Failed("Couldn't reach GitHub".into());
        assert_eq!(u.status(), ("Couldn't reach GitHub".to_string(), true));
    }

    /// Live: GitHub's latest release parses (read-only, one request).
    /// Run: cargo test -p vrv live_latest_release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_latest_release() {
        let r = check().expect("GitHub answers");
        println!("{r:?}");
        assert!(parse_version(&r.version).is_some() && r.sha256.len() == 64 && r.size > 1_000_000);
    }
}
