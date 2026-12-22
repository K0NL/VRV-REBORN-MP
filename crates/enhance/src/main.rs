//! vrv-enhance: a video file, enhanced by this PC's RTX card, as a stream.
//!
//! VRV Server starts it like FFmpeg, as a program of its own: it opens a file,
//! begins at a time, and writes fragmented MP4 to its output, only the
//! picture, until its input closes or its output does. It contains Veyra's
//! engine (GPL-3.0) and belongs to VRV, beside vrv-reborn.exe, whose engine
//! files it uses; the server knows no more of it than this text.
//!
//!   vrv-enhance --can              what this PC has, as JSON
//!   vrv-enhance --file <path> ...  one file, from --at to its end
//!   vrv-enhance --serve            waits for orders on its input, a line each:
//!
//!     file <number> <json>         open this file: {"file", "effects", "codec",
//!                                  "hdr", "level", "quality", "kbps", "part",
//!                                  "frame", "first", "aspect"}, as the options
//!                                  of the same names. The effects stay loaded:
//!                                  the first file takes seconds, the next ones
//!                                  a moment
//!     go <number> <seconds>        play it from there, whatever it did before
//!     (its input closes)           end
//!
//! What it writes: `free` boxes with "vrv <word> ..." between the MP4's own.
//!
//!     ready <number> <json>        that file is open: what comes out of it
//!     go <number>                  what follows is for that order: a start
//!                                  (ftyp, moov), then fragments, one a part,
//!                                  numbered from 1 for part 0
//!     made <number> <part> <ms> <ms>  that part took so long to make, and
//!                                  plays so long
//!     end <number>                 that was the file's end
//!     broken <number> <why>        the file, or its playing, failed; the
//!                                  program ends
//!
//! Players pass over them, so what it writes is also a video as it is.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod engine;
mod look;
mod mp4;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use mp4::Sample;
use serde_json::Value;

/// A file, and what's to be made of it.
#[derive(Clone, Debug, PartialEq)]
struct Job {
    file: String,
    effects: String,
    h264: bool,
    hdr: bool,
    level: u32,
    quality: u32,
    kbps: u32,
    part: f64,
    frame: f64,
    first: f64,
    aspect: f64,
}

impl Default for Job {
    fn default() -> Self {
        Job { file: String::new(), effects: String::new(), h264: false, hdr: false, level: 0, quality: 24, kbps: 40_000, part: 2.0, frame: 0.0, first: 0.0, aspect: 0.0 }
    }
}

impl Job {
    /// One of its settings, by name. An error: there's no such setting, or no
    /// such value.
    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let number = || value.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).ok_or(format!("{name}: {value} isn't a number it can use"));
        match name {
            "file" => self.file = value.into(),
            "effects" => self.effects = value.into(),
            "codec" => {
                self.h264 = match value {
                    "h265" => false,
                    "h264" => true,
                    v => return Err(format!("codec: {v}? h265 or h264")),
                }
            }
            "hdr" => self.hdr = matches!(value, "" | "1" | "true"),
            "level" => self.level = number()? as u32,
            "quality" => self.quality = (number()? as u32).clamp(1, 51),
            "kbps" => self.kbps = (number()? as u32).clamp(500, 400_000),
            "part" => self.part = number()?.clamp(0.5, 20.0),
            // A picture takes between a 500th of a second and one: else it
            // isn't known.
            "frame" => self.frame = Some(number()?).filter(|f| (0.002..1.0).contains(f)).unwrap_or(0.0),
            "first" => self.first = number()?,
            "aspect" => self.aspect = number()?,
            _ => return Err(format!("{name}?")),
        }
        Ok(())
    }

    fn read(json: &str) -> Result<Job, String> {
        let Ok(Value::Object(all)) = serde_json::from_str(json) else { return Err("that isn't JSON".into()) };
        let mut j = Job::default();
        for (k, v) in all {
            match v {
                Value::String(s) => j.set(&k, &s)?,
                v => j.set(&k, &v.to_string())?,
            }
        }
        if j.file.is_empty() { Err("no file".into()) } else { Ok(j) }
    }

    fn wish(&self) -> Result<engine::Wish<'_>, String> {
        let look::Look { settings, every } = look::read(&self.effects)?;
        Ok(engine::Wish { file: &self.file, settings, every, hevc: !self.h264, hdr: self.hdr, level: self.level, quality: self.quality, kbps: self.kbps, part: self.part, frame: self.frame, first: self.first })
    }
}

struct Args {
    can: bool,
    serve: bool,
    job: Job,
    at: f64,
    /// End after so many seconds of video.
    length: f64,
    log: Option<PathBuf>,
}

fn usage() -> String {
    format!(
        "vrv-enhance --can\nvrv-enhance --serve [--log <file>]\nvrv-enhance --file <path> [--at <seconds>] [--length <seconds>] [--effects <words>]\n  \
         [--codec h265|h264] [--hdr] [--level <n>] [--quality <1..51>] [--kbps <most>] [--part <seconds>]\n  \
         [--frame <seconds a picture>] [--first <seconds>] [--aspect <shape>] [--log <file>]\n\
         Effects, with commas between them:\n{}",
        look::WORDS
    )
}

fn args() -> Result<Args, String> {
    let mut a = Args { can: false, serve: false, job: Job::default(), at: 0.0, length: f64::INFINITY, log: None };
    let mut it = std::env::args_os().skip(1);
    while let Some(x) = it.next() {
        let name = x.to_string_lossy().into_owned();
        let mut value = || it.next().and_then(|v| v.into_string().ok()).ok_or(format!("{name} needs a value"));
        let number = |v: String| v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).ok_or(format!("{v} isn't a number it can use"));
        match name.as_str() {
            "--can" => a.can = true,
            "--serve" => a.serve = true,
            "--at" => a.at = number(value()?)?,
            "--length" => a.length = number(value()?)?,
            "--log" => a.log = Some(value()?.into()),
            "--hdr" => a.job.hdr = true,
            n => {
                let Some(n) = n.strip_prefix("--") else { return Err(usage()) };
                let v = value()?;
                a.job.set(n, &v).map_err(|e| format!("{e}\n{}", usage()))?;
            }
        }
    }
    if a.can || a.serve || !a.job.file.is_empty() { Ok(a) } else { Err(usage()) }
}

/// Ends at once: the driver takes back what the card holds, and the engine's
/// own farewell would take a second.
fn leave(code: i32) -> ! {
    engine::flush_log();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn TerminateProcess(process: isize, code: u32) -> i32;
    }
    // SAFETY: this very process.
    unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    std::process::exit(code)
}

fn main() {
    let a = args().unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2)
    });
    if let Some(p) = &a.log {
        engine::log_to(p);
    }
    if a.can {
        println!("{}", can());
        leave(0);
    }
    let r = if a.serve { serve() } else { once(&a) };
    if let Err(why) = &r {
        eprintln!("{why}");
    }
    leave(r.is_err() as i32)
}

/// What this PC can do.
fn can() -> Value {
    let (card, parts) = (engine::card(), engine::parts());
    let has = |f: fn(&veyra_sys::veyra_runtime_info) -> u8| parts.as_ref().is_some_and(|p| f(p) != 0);
    let nvidia = card.as_ref().is_some_and(|c| c.nvidia);
    serde_json::json!({
        "version": 1,
        "card": card.as_ref().map(|c| c.name.clone()),
        "driver": card.as_ref().map(|c| c.driver.clone()),
        "device": card.as_ref().map(|c| c.device),
        "memory": card.as_ref().map(|c| c.memory),
        "nvidia": nvidia,
        "engine": has(|p| p.shaders_present),
        // RTX Video SR, its deblurring; VFG; DLSS's upscaling and frame
        // generation; RTX Video HDR: whether NVIDIA's files for it are here.
        "sharpen": nvidia && has(|p| p.rtx_video_sr_183 | p.rtx_video_sr),
        "deblur": nvidia && has(|p| p.rtx_video_sr_183),
        "smooth": nvidia && has(|p| p.vfg),
        "dlss": nvidia && has(|p| p.dlss_sr),
        "dlssfg": nvidia && has(|p| p.dlss_fg),
        "hdr": nvidia && has(|p| p.rtx_video_hdr),
    })
}

// ---- orders

#[derive(Clone, Debug, PartialEq)]
enum Order {
    File(u64, String),
    Go(u64, f64),
}

fn order(line: &str) -> Option<Order> {
    let mut w = line.trim().splitn(3, ' ');
    let (word, number, rest) = (w.next()?, w.next()?.parse().ok()?, w.next()?);
    match word {
        "file" => Some(Order::File(number, rest.into())),
        "go" => Some(Order::Go(number, rest.parse().ok().filter(|t: &f64| t.is_finite() && *t >= 0.0)?)),
        _ => None,
    }
}

/// The last file asked for, and where to play it from. Earlier orders don't
/// matter any more.
#[derive(Default)]
struct Now {
    file: Option<(u64, String)>,
    go: Option<(u64, f64)>,
}

#[derive(Default)]
struct Desk {
    now: Mutex<Now>,
    news: Condvar,
    stopper: Mutex<Option<engine::Stopper>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Desk {
    fn give(&self, o: Order) {
        {
            let mut n = lock(&self.now);
            match o {
                Order::File(i, job) => *n = Now { file: Some((i, job)), go: None },
                Order::Go(i, at) => n.go = Some((i, at)),
            }
        }
        self.news.notify_all();
        if let Some(s) = *lock(&self.stopper) {
            s.stop();
        }
    }

    /// Order `go` is still what's wanted.
    fn still(&self, go: u64) -> bool {
        lock(&self.now).go.is_some_and(|g| g.0 == go)
    }

    /// What's next after file `file` and order `go`.
    fn next(&self, file: u64, go: u64) -> Order {
        let mut n = lock(&self.now);
        loop {
            match (&n.file, &n.go) {
                (Some((i, job)), _) if *i != file => return Order::File(*i, job.clone()),
                (Some(_), Some((i, at))) if *i != go => return Order::Go(*i, *at),
                _ => n = self.news.wait(n).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }
}

// ---- what comes out

/// Writes to whoever started this. When nobody reads any more, that's it.
struct Out {
    to: std::io::StdoutLock<'static>,
    /// How long it has been held back, in all.
    held: Duration,
}

impl Out {
    fn new() -> Out {
        Out { to: std::io::stdout().lock(), held: Duration::ZERO }
    }

    fn write(&mut self, b: &[u8]) {
        let begun = Instant::now();
        if self.to.write_all(b).and_then(|()| self.to.flush()).is_err() {
            leave(0);
        }
        self.held += begun.elapsed();
    }

    fn say(&mut self, text: &str) {
        self.write(&mp4::word(text));
    }
}

/// Ticks a second in which every picture takes a whole number of them.
fn ticks(rate: u32) -> u32 {
    let rate = rate.max(1);
    rate * 10_000u32.div_ceil(rate)
}

/// An open file: how its stream starts, and what's said about it.
struct Opened {
    start: Vec<u8>,
    hevc: bool,
    /// Ticks a second, and what one picture takes.
    scale: f64,
    one: u64,
    about: Value,
}

impl Opened {
    fn of(s: &engine::Stream, j: &Job) -> Result<Opened, String> {
        let i = &s.info;
        let track = mp4::Track { hevc: !j.h264, width: i.width, height: i.height, aspect: j.aspect, hdr: i.hdr != 0, scale: ticks(i.rate_num), sets: mp4::sets(!j.h264, s.headers()) };
        let start = track.start().ok_or("the encoder's headers aren't whole")?;
        let rate = i.rate_num as f64 / i.rate_den.max(1) as f64;
        let about = serde_json::json!({
            "codec": track.codec(), "width": i.width, "height": i.height, "rate": rate, "times": i.multiplier, "hdr": i.hdr != 0,
            "from": [i.source_width, i.source_height], "sharpened": i.sr != 0, "hardware": i.hardware_decode != 0, "memory_mb": i.memory_mb,
            "open_ms": i.open_ms, "device_ms": i.device_ms, "file_ms": i.file_ms, "effects_ms": i.effects_ms, "encoder_ms": i.encoder_ms,
        });
        Ok(Opened { start, hevc: !j.h264, scale: track.scale as f64, one: (track.scale as f64 / rate).round() as u64, about })
    }
}

/// Collects a part's pictures and writes it when the next one begins.
struct Parts<'a> {
    out: &'a mut Out,
    order: u64,
    scale: f64,
    part: u32,
    pictures: Vec<Sample>,
    begun: Instant,
    held: Duration,
}

impl Parts<'_> {
    fn finish(&mut self, end: u64) {
        let Some(first) = self.pictures.first().map(|s| s.at) else { return };
        let took = self.begun.elapsed().saturating_sub(self.out.held - self.held);
        self.out.write(&mp4::fragment(self.part + 1, &self.pictures, end));
        self.out.say(&format!("made {} {} {:.0} {:.0}", self.order, self.part, took.as_secs_f64() * 1000.0, (end - first) as f64 / self.scale * 1000.0));
        self.pictures.clear();
        (self.begun, self.held) = (Instant::now(), self.out.held);
    }
}

/// Plays `f` from `at` on, for `length` seconds, as long as it's `wanted`.
/// True: to its end.
fn play(s: &mut engine::Stream, f: &Opened, out: &mut Out, order: u64, at: f64, length: f64, wanted: impl Fn() -> bool) -> Result<bool, String> {
    out.say(&format!("go {order}"));
    out.write(&f.start);
    let held = out.held;
    let mut p = Parts { out, order, scale: f.scale, part: 0, pictures: Vec::new(), begun: Instant::now(), held };
    let (r, totals) = s.run(at, |x| {
        if !wanted() {
            return false;
        }
        let ticks = (x.time * f.scale).round().max(0.0) as u64;
        // A run begins with a keyframe, and each part with one.
        if x.key {
            p.finish(ticks);
            p.part = x.part;
        }
        if x.time >= at + length {
            p.finish(ticks);
            return false;
        }
        p.pictures.push(Sample { data: mp4::picture(f.hevc, x.data), at: ticks, key: x.key });
        true
    });
    if r.is_ok() && length.is_finite() {
        eprintln!("{totals:?}");
    }
    if r? {
        let end = p.pictures.last().map_or(0, |s| s.at + f.one);
        p.finish(end);
        p.out.say(&format!("end {order}"));
        return Ok(true);
    }
    Ok(false)
}

fn once(a: &Args) -> Result<(), String> {
    let mut s = engine::Stream::open(&a.job.wish()?)?;
    let f = Opened::of(&s, &a.job)?;
    let mut out = Out::new();
    out.say(&format!("ready 1 {}", f.about));
    play(&mut s, &f, &mut out, 1, a.at, a.length, || true).map(|_| ())
}

fn serve() -> Result<(), String> {
    let desk = Arc::new(Desk::default());
    let listens = desk.clone();
    // From the start, so a server that ends meanwhile isn't outlived.
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(o) = order(&line) {
                listens.give(o);
            }
        }
        leave(0)
    });
    let mut out = Out::new();
    let mut open: Option<(engine::Stream, Opened)> = None;
    let (mut file, mut go) = (0, 0);
    loop {
        match desk.next(file, go) {
            Order::File(i, job) => {
                (file, go) = (i, 0);
                // Orders that come meanwhile wait: half opened is no good.
                *lock(&desk.stopper) = None;
                let r = Job::read(&job).and_then(|j| {
                    let s = match open.take() {
                        Some((mut s, _)) => s.turn(&j.wish()?).map(|()| s)?,
                        None => engine::Stream::open(&j.wish()?)?,
                    };
                    let f = Opened::of(&s, &j)?;
                    Ok((s, f))
                });
                match r {
                    Ok((s, f)) => {
                        out.say(&format!("ready {i} {}", f.about));
                        *lock(&desk.stopper) = Some(s.stopper());
                        open = Some((s, f));
                    }
                    // The card may be in a state nothing works in: a new
                    // process begins afresh.
                    Err(why) => {
                        out.say(&format!("broken {i} {why}"));
                        return Err(why);
                    }
                }
            }
            Order::Go(i, at) => {
                go = i;
                let Some((s, f)) = &mut open else { continue };
                match play(s, f, &mut out, i, at, f64::INFINITY, || desk.still(i)) {
                    // Stopped, though nobody asked for anything else: that was
                    // meant for the run before. Again.
                    Ok(false) if desk.still(i) => go = 0,
                    Ok(_) => {}
                    Err(why) => {
                        out.say(&format!("broken {i} {why}"));
                        return Err(why);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders() {
        assert_eq!(order("go 7 120.5\r"), Some(Order::Go(7, 120.5)));
        assert_eq!(order(r#"file 3 {"file": "C:\\a b.mkv"}"#), Some(Order::File(3, r#"{"file": "C:\\a b.mkv"}"#.into())));
        for bad in ["", "go", "go 1", "go x 1", "go 1 -2", "go 1 NaN", "stop 1 2"] {
            assert_eq!(order(bad), None, "{bad}");
        }
        let d = Desk::default();
        d.give(Order::File(1, "a".into()));
        d.give(Order::Go(1, 0.0));
        d.give(Order::Go(2, 5.0));
        // First the file, then only the last place asked for.
        assert_eq!((d.next(0, 0), d.next(1, 0), d.still(2), d.still(1)), (Order::File(1, "a".into()), Order::Go(2, 5.0), true, false));
        // Another file: where the last one was to play from is over.
        d.give(Order::File(2, "b".into()));
        assert_eq!((d.next(1, 2), d.still(2)), (Order::File(2, "b".into()), false));
    }

    #[test]
    fn jobs() {
        let j = Job::read(r#"{"file":"D:\\ä.mkv","effects":"size=1440","codec":"h264","kbps":12000,"frame":0.0417083,"aspect":1.7778,"hdr":true}"#).unwrap();
        assert_eq!((j.file.as_str(), j.effects.as_str(), j.h264, j.kbps, j.frame, j.hdr, j.part), ("D:\\ä.mkv", "size=1440", true, 12000, 0.0417083, true, 2.0));
        assert_eq!(Job::read(r#"{"file":"a","frame":7,"quality":99}"#).map(|j| (j.frame, j.quality)), Ok((0.0, 51)));
        for bad in ["", "{}", r#"{"file":"a","what":1}"#, r#"{"file":"a","codec":"av1"}"#, r#"{"file":"a","kbps":-1}"#] {
            assert!(Job::read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pictures_take_whole_ticks() {
        assert_eq!(ticks(120_000), 120_000); // 1001 each at 119.88 a second
        assert_eq!((ticks(125), ticks(24_000), ticks(0)), (10_000, 24_000, 10_000));
        for (rate, den) in [(24_000u32, 1001u32), (96_000, 1001), (25, 1), (60, 1), (72_000, 1001)] {
            assert_eq!(ticks(rate) as u64 * den as u64 % rate as u64, 0, "{rate}/{den}");
        }
    }

    #[test]
    fn it_fits_the_engine() {
        // SAFETY: no arguments.
        assert_eq!(unsafe { veyra_sys::stream::veyra_stream_version() }, veyra_sys::stream::VEYRA_STREAM_VERSION);
    }
}
