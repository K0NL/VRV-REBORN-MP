//! Settings → NVIDIA features. NVIDIA licenses its components separately, so
//! VRV doesn't ship them: this installs them (crate nvsetup), DLSS and NVIDIA
//! Video Effects straight from NVIDIA, the RTX Video SDK from the zip the user
//! downloads at NVIDIA after signing in. Also says what this PC's graphics
//! card can do with them.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nvsetup::Part;
use slint::{ModelRc, VecModel};

use crate::{NvPart, NvView};

/// From the install threads to the UI thread.
pub enum NvEvent {
    Progress(Part, u64, u64),
    Done(Part),
    Failed(Part, String),
    /// DLSS NR copied in (or not).
    NrDone,
    NrFailed(String),
}

#[derive(Default, Clone)]
struct Row {
    busy: bool,
    done: u64,
    total: u64,
    failed: bool,
}

/// How long VRV keeps looking in Downloads for the SDK zip.
const WATCH_FOR: Duration = Duration::from_secs(30 * 60);

fn idx(p: Part) -> usize {
    match p {
        Part::Dlss => 0,
        Part::Vfx => 1,
        Part::RtxSdk => 2,
    }
}

pub struct NvidiaSetup {
    /// Veyra's application root: runtime_local\ is here.
    pub root: PathBuf,
    /// Downloads in progress (the 416 MB wheel is deleted once installed).
    cache: PathBuf,
    rows: [Row; 3],
    installed: [bool; 3],
    cancel: Arc<AtomicBool>,
    /// Looking in Downloads for the SDK zip: since when, and the last zip/size seen.
    watch: Option<(Instant, Option<(PathBuf, u64)>)>,
    /// Something was installed this session: the engine loads it on restart.
    newly: bool,
    message: Option<(String, bool)>,
    gpu: Option<(String, bool)>,
    /// DLSS NR: installed, a copy found in a Veyra install, being copied, failed.
    nr: bool,
    nr_found: Option<PathBuf>,
    nr_busy: bool,
    nr_failed: bool,
}

impl NvidiaSetup {
    pub fn new(cache: PathBuf) -> Self {
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
        let mut s = Self {
            root: nvsetup::app_root(&exe_dir),
            cache,
            rows: Default::default(),
            installed: [false; 3],
            cancel: Arc::new(AtomicBool::new(false)),
            watch: None,
            newly: false,
            message: None,
            gpu: crate::display::gpu_name(),
            nr: false,
            nr_found: None,
            nr_busy: false,
            nr_failed: false,
        };
        s.refresh();
        s
    }

    pub fn refresh(&mut self) {
        for p in Part::ALL {
            self.installed[idx(p)] = nvsetup::installed(&self.root, p);
        }
        self.nr = nvsetup::nr_installed(&self.root);
        self.nr_found = std::env::var_os("LOCALAPPDATA").and_then(|d| nvsetup::find_nr(Path::new(&d)));
    }

    /// An RTX 50 (Blackwell) card: NVIDIA's DLSS NR runs on those only.
    pub fn rtx50(&self) -> bool {
        self.gpu.as_ref().is_some_and(|(name, nvidia)| *nvidia && rtx_series(name) == Some(50))
    }

    /// The player can turn DLSS NR on.
    pub fn nr_ok(&self) -> bool {
        self.nr && self.rtx50()
    }

    /// Under the switch in the Enhance panel.
    pub fn nr_note(&self) -> String {
        if !self.rtx50() {
            "NVIDIA’s neural noise reduction from DLSS 5 (experimental). It needs an RTX 50 card.".into()
        } else if !self.nr {
            "NVIDIA’s neural noise reduction from DLSS 5 (experimental). Its file isn’t installed yet: Settings → NVIDIA features → DLSS NR.".into()
        } else {
            "NVIDIA’s neural noise reduction from DLSS 5 (experimental), after upscaling. Removes noise and compression artefacts; costs more GPU time than Video denoise.".into()
        }
    }

    /// Copies DLSS NR in from `src` (checked like every NVIDIA file).
    pub fn install_nr(&mut self, src: PathBuf) {
        if self.nr_busy {
            return;
        }
        if !nvsetup::writable(&self.root) {
            self.note(format!("VRV can’t write to {}.", self.root.display()), true);
            return;
        }
        self.nr_busy = true;
        self.nr_failed = false;
        let root = self.root.clone();
        let _ = std::thread::Builder::new().name("vrv-nvidia-nr".into()).spawn(move || {
            post(match nvsetup::install_nr(&root, &src) {
                Ok(()) => NvEvent::NrDone,
                Err(e) => NvEvent::NrFailed(e),
            });
        });
    }

    /// Copies DLSS NR in from the Veyra install it was found in.
    pub fn install_nr_found(&mut self) {
        if let Some(src) = self.nr_found.clone() {
            self.install_nr(src);
        }
    }

    pub fn missing(&self) -> Vec<Part> {
        Part::ALL.into_iter().filter(|p| !self.installed[idx(*p)]).collect()
    }

    pub fn busy(&self) -> bool {
        self.rows.iter().any(|r| r.busy)
    }

    pub fn watching(&self) -> bool {
        self.watch.is_some()
    }

    pub fn note(&mut self, text: impl Into<String>, warn: bool) {
        self.message = Some((text.into(), warn));
    }

    /// Downloads and installs DLSS and/or Video Effects, one after the other.
    pub fn download(&mut self, parts: Vec<Part>) {
        let parts: Vec<Part> = parts.into_iter().filter(|p| *p != Part::RtxSdk).collect();
        if parts.is_empty() {
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        for p in &parts {
            self.rows[idx(*p)] = Row { busy: true, ..Default::default() };
        }
        let (root, cache, cancel) = (self.root.clone(), self.cache.clone(), self.cancel.clone());
        let _ = std::thread::Builder::new().name("vrv-nvidia-setup".into()).spawn(move || {
            for part in parts {
                if cancel.load(Ordering::Relaxed) {
                    post(NvEvent::Failed(part, "cancelled".into()));
                    continue;
                }
                // At most ~7 updates a second reach the UI.
                let mut last = Instant::now() - Duration::from_secs(1);
                let mut progress = |done: u64, total: u64| {
                    if done >= total || last.elapsed() >= Duration::from_millis(150) {
                        last = Instant::now();
                        post(NvEvent::Progress(part, done, total));
                    }
                };
                let result = match part {
                    Part::Dlss => nvsetup::install_dlss(&root, &cache, None, &mut progress, &cancel),
                    _ => nvsetup::install_vfx(&root, &cache, false, &mut progress, &cancel),
                };
                post(match result {
                    Ok(()) => NvEvent::Done(part),
                    Err(e) => NvEvent::Failed(part, e),
                });
            }
        });
    }

    /// Installs the RTX Video SDK from the zip the user downloaded.
    pub fn install_zip(&mut self, zip: PathBuf) {
        self.watch = None;
        self.rows[idx(Part::RtxSdk)] = Row { busy: true, ..Default::default() };
        let (root, cache) = (self.root.clone(), self.cache.clone());
        let _ = std::thread::Builder::new().name("vrv-nvidia-sdk".into()).spawn(move || {
            post(match nvsetup::install_rtx_sdk(&root, &zip, &cache) {
                Ok(()) => NvEvent::Done(Part::RtxSdk),
                Err(e) => NvEvent::Failed(Part::RtxSdk, e),
            });
        });
    }

    /// Start looking in Downloads for the SDK zip.
    pub fn watch(&mut self) {
        self.watch = Some((Instant::now(), None));
    }

    /// Every couple of seconds while watching: the SDK zip once its download
    /// has finished (the same size on two looks in a row).
    pub fn poll(&mut self, downloads: &Path) -> Option<PathBuf> {
        if self.watch.as_ref()?.0.elapsed() > WATCH_FOR {
            self.watch = None;
            self.note("Stopped looking for the RTX Video SDK download. Once you have it, use Add SDK zip….", false);
            return None;
        }
        let zip = nvsetup::find_sdk_zip(downloads)?;
        let size = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
        let seen = &mut self.watch.as_mut()?.1;
        if size > 0 && seen.as_ref().is_some_and(|(p, s)| *p == zip && *s == size) {
            return Some(zip);
        }
        *seen = Some((zip, size));
        None
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if self.watch.take().is_some() && !self.busy() {
            self.note("Stopped.", false);
        }
    }

    pub fn event(&mut self, e: NvEvent) {
        match e {
            NvEvent::Progress(p, done, total) => {
                let r = &mut self.rows[idx(p)];
                r.done = done;
                r.total = total;
            }
            NvEvent::Done(p) => {
                self.rows[idx(p)] = Row::default();
                self.refresh();
                self.newly = true;
                if !self.busy() && !self.watching() {
                    let missing = self.missing();
                    self.note(
                        if missing.is_empty() {
                            "Every NVIDIA component is installed. Restart VRV to turn them on.".to_string()
                        } else {
                            format!("Installed. Restart VRV to turn them on. Still missing: {}.", names(&missing))
                        },
                        false,
                    );
                }
            }
            NvEvent::Failed(p, err) => {
                self.rows[idx(p)] = Row { failed: true, ..Default::default() };
                if err == "cancelled" {
                    self.note("Cancelled.", false);
                } else {
                    self.note(format!("{} didn’t install: {err}", p.name()), true);
                }
            }
            NvEvent::NrDone => {
                self.nr_busy = false;
                self.refresh();
                self.note("DLSS NR is installed: turn it on in the player’s Enhance panel → Picture → AI noise reduction.", false);
            }
            NvEvent::NrFailed(err) => {
                self.nr_busy = false;
                self.nr_failed = true;
                self.note(format!("DLSS NR didn’t install: {err}"), true);
            }
        }
    }

    pub fn view(&self) -> NvView {
        let parts: Vec<NvPart> = Part::ALL
            .iter()
            .map(|&p| {
                let r = &self.rows[idx(p)];
                let installed = self.installed[idx(p)];
                let state = if r.busy {
                    if r.total > 0 { format!("{}%", r.done * 100 / r.total) } else { "Installing…".into() }
                } else if installed {
                    "Installed".into()
                } else if r.failed {
                    "Didn’t install".into()
                } else if p == Part::RtxSdk && self.watching() {
                    "Waiting for your download…".into()
                } else {
                    "Not installed".into()
                };
                NvPart {
                    name: p.name().into(),
                    unlocks: p.unlocks().into(),
                    source: format!("{} · {} MB", p.source(), p.size_mb()).into(),
                    state: state.into(),
                    installed,
                    busy: r.busy,
                    progress: if r.busy && r.total > 0 { r.done as f32 / r.total as f32 } else { -1.0 },
                    failed: r.failed && !installed,
                }
            })
            .collect();
        let (gpu, note) = gpu_text(self.gpu.as_ref());
        let (message, warn) = self.message.clone().unwrap_or_default();
        let nr_state = if self.nr_busy {
            "Copying…"
        } else if self.nr {
            "Installed"
        } else if !self.rtx50() {
            "Needs an RTX 50 card"
        } else if self.nr_failed {
            "Didn’t install"
        } else {
            "Not installed"
        };
        NvView {
            nr_state: nr_state.into(),
            nr_installed: self.nr,
            nr_busy: self.nr_busy,
            nr_failed: self.nr_failed && !self.nr,
            nr_can_copy: self.nr_found.is_some(),
            nr_gpu_ok: self.rtx50(),
            gpu: gpu.into(),
            note: note.into(),
            parts: ModelRc::new(VecModel::from(parts)),
            busy: self.busy(),
            all: self.missing().is_empty(),
            watching: self.watching(),
            restart: self.newly && !self.busy(),
            message: message.into(),
            warn,
        }
    }

    /// One line for the Picture and Motion tabs; "" when nothing is missing.
    pub fn hint(&self) -> String {
        if self.newly && !self.busy() {
            "NVIDIA components installed: restart VRV to turn them on.".into()
        } else if !self.missing().is_empty() {
            "Some of these effects need NVIDIA’s own components: Settings → NVIDIA features sets them up.".into()
        } else {
            String::new()
        }
    }
}

fn post(e: NvEvent) {
    let _ = slint::invoke_from_event_loop(move || crate::app::on_nvidia(e));
}

fn names(parts: &[Part]) -> String {
    parts.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
}

/// GeForce RTX generation from the adapter's name: 20, 30, 40 or 50.
pub fn rtx_series(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    if n.contains("blackwell") {
        return Some(50);
    }
    if n.contains("ada generation") || n.ends_with(" ada") {
        return Some(40);
    }
    if n.contains("quadro rtx") {
        return Some(20);
    }
    let rest = &n[n.find("rtx ")? + 4..];
    if rest.starts_with('a') {
        return Some(30); // RTX A2000-A6000 (Ampere)
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    match (digits.len(), digits.chars().next()) {
        (4, Some(c @ '2'..='5')) => Some(c.to_digit(10)? * 10),
        _ => None,
    }
}

/// The graphics card line and what it can do in VRV.
pub fn gpu_text(gpu: Option<&(String, bool)>) -> (String, String) {
    let Some((name, nvidia)) = gpu else {
        return (
            "Graphics card: not found".into(),
            "VRV is built for NVIDIA GeForce RTX cards; without one, NVIDIA’s effects stay off.".into(),
        );
    };
    let note = match (nvidia, rtx_series(name)) {
        (true, Some(50)) => "RTX 50 series: everything in VRV works here, including DLSS Frame Generation up to 6X and NVIDIA VFG up to 8X.".to_string(),
        (true, Some(40)) => "RTX 40 series: DLSS Frame Generation runs at 2X; 3X–6X (like the DLSS FG 4X preset) need an RTX 50 card. NVIDIA VFG, RTX Video upscaling and HDR, DLSS and DLAA work.".to_string(),
        // Veyra runs VFG on SM86 (every RTX 30) through VfgAmpereCompat, which
        // accepts only the nvVFXVideoFrameGeneration.dll nvsetup pins; RTX 20
        // (SM75) is refused (VfgBackend: "requires SM86 (experimental), Ada or
        // Blackwell"). Its hint for RTX 30 suggests 2X at High or Medium first.
        (true, Some(30)) => "RTX 30 series: RTX Video upscaling and HDR, DLSS upscaling and DLAA work. NVIDIA VFG runs in Veyra’s experimental RTX 30 mode, 2X–8X (Veyra suggests 2X at High or Medium first). DLSS Frame Generation doesn’t run on RTX 30 cards.".to_string(),
        (true, Some(s)) => format!(
            "RTX {s} series: RTX Video upscaling and HDR, DLSS upscaling and DLAA work. NVIDIA’s frame generation (VFG and DLSS FG) doesn’t run on RTX {s} cards."
        ),
        (true, None) => "This NVIDIA card has no RTX features, so NVIDIA’s effects stay off. Playback and VRV’s own effects should still work (untested).".to_string(),
        (false, _) => "Not an NVIDIA card: VRV is built and tested for NVIDIA GeForce RTX, so NVIDIA’s effects stay off here.".to_string(),
    };
    (format!("Graphics card: {name}"), note)
}

#[cfg(test)]
mod tests {
    use super::{gpu_text, rtx_series};

    #[test]
    fn rtx_30_and_20_notes() {
        let note = |name: &str| gpu_text(Some(&(name.to_string(), true))).1;
        let n30 = note("NVIDIA GeForce RTX 3080 Ti");
        assert!(n30.contains("NVIDIA VFG runs in Veyra’s experimental RTX 30 mode"), "{n30}");
        assert!(!n30.contains("RTX 40 or 50"), "{n30}");
        assert_eq!(note("NVIDIA RTX A4000"), n30, "RTX A-series cards are Ampere too");
        let n20 = note("NVIDIA GeForce RTX 2060 SUPER");
        assert!(n20.contains("(VFG and DLSS FG) doesn’t run on RTX 20 cards"), "{n20}");
    }

    #[test]
    fn series_from_names() {
        assert_eq!(rtx_series("NVIDIA GeForce RTX 5070"), Some(50));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 5090 D"), Some(50));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 4060 Laptop GPU"), Some(40));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 3080 Ti"), Some(30));
        assert_eq!(rtx_series("NVIDIA GeForce RTX 2060 SUPER"), Some(20));
        assert_eq!(rtx_series("NVIDIA RTX 2000 Ada Generation"), Some(40));
        assert_eq!(rtx_series("NVIDIA RTX PRO 6000 Blackwell Workstation Edition"), Some(50));
        assert_eq!(rtx_series("NVIDIA RTX A4000"), Some(30));
        assert_eq!(rtx_series("Quadro RTX 5000"), Some(20));
        assert_eq!(rtx_series("NVIDIA GeForce GTX 1660 SUPER"), None);
        assert_eq!(rtx_series("AMD Radeon RX 7900 XTX"), None);
    }
}
