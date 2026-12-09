//! Frame profiler, on with `FLORM_PROFILE=1`: in a corner, the frames per second, the time of a
//! frame (average, worst), the parts of the window that cost the most, and what asks egui to
//! redraw when nothing happens (a timer, a spinner…). Off, the parts are still timed (a few clock
//! reads per frame): a frame over `SLOW` is written to `slow-frames.log`, to find the freezes that
//! come once in a while.

use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// When the process started (set first thing in `main`), for the startup times.
pub static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// The steps of the startup and when each ended, written to stderr after the first frame.
static STARTUP: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());

/// The startup step `name` ends here (kept only with `FLORM_PROFILE`, see `Profiler::end`).
pub(crate) fn startup_mark(name: &'static str) {
    if let Ok(mut v) = STARTUP.lock() {
        v.push((name, Instant::now()));
    }
}

/// A frame this long is a freeze: written to the log.
const SLOW: Duration = Duration::from_millis(150);

/// How far back the numbers go.
const WINDOW: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Profiler {
    pub(super) on: bool,
    /// Start of the frame being measured, and of its current part.
    start: Option<Instant>,
    part: Option<Instant>,
    /// Time of each part in this frame.
    parts: Vec<(&'static str, Duration)>,
    /// The frames of the last seconds: when, how long, their parts, why they were drawn.
    frames: VecDeque<Frame>,
    /// When the numbers were last written to stderr.
    logged: Option<Instant>,
    /// The startup times were written (after the first frame).
    startup_done: bool,
    /// The thread's scheduler numbers at the start of the frame (Linux).
    sched: Option<Sched>,
}

/// Where the time of the UI thread went, from the kernel (Linux): on a processor, waiting for one
/// (other programs had them), and its page faults read from disk. Wall time minus both is time
/// blocked (a lock, the disk, the graphics driver).
#[derive(Clone, Copy)]
struct Sched {
    run_ns: u64,
    wait_ns: u64,
    majflt: u64,
}

fn sched() -> Option<Sched> {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
        let mut it = s.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
        let (run_ns, wait_ns) = (it.next()?, it.next()?);
        let st = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
        // fields after the ")" of the name: state is field 3, majflt field 12
        let majflt = st.rsplit_once(')')?.1.split_whitespace().nth(9)?.parse().ok()?;
        Some(Sched { run_ns, wait_ns, majflt })
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// "calcul 12 ms, attente du processeur 300 ms, bloqué 40 ms, 3 lectures disque" for a frame.
fn sched_text(a: Sched, b: Sched, took: Duration) -> String {
    let ms = |ns: u64| ns as f64 / 1e6;
    let (run, wait) = (ms(b.run_ns.saturating_sub(a.run_ns)), ms(b.wait_ns.saturating_sub(a.wait_ns)));
    let blocked = (took.as_secs_f64() * 1000.0 - run - wait).max(0.0);
    let mut t = format!(" [calcul {run:.0} ms, attente du processeur {wait:.0} ms, bloqué {blocked:.0} ms");
    let faults = b.majflt.saturating_sub(a.majflt);
    if faults > 0 {
        t.push_str(&format!(", {faults} lectures de mémoire sur disque"));
    }
    t.push(']');
    t
}

struct Frame {
    at: Instant,
    took: Duration,
    parts: Vec<(&'static str, Duration)>,
    causes: Vec<String>,
}

impl Profiler {
    pub(super) fn new() -> Self {
        Self { on: std::env::var_os("FLORM_PROFILE").is_some_and(|v| !v.is_empty() && v != "0"), ..Default::default() }
    }

    /// A frame starts (after the pacing sleep: only the work is counted).
    pub(super) fn begin(&mut self) {
        {
            if self.on && !self.startup_done {
                startup_mark("attente de la 1re image");
            }
            let now = Instant::now();
            self.start = Some(now);
            self.part = Some(now);
            self.parts.clear();
            self.sched = sched();
        }
    }

    /// The part `name` of the frame ends here.
    pub(super) fn mark(&mut self, name: &'static str) {
        if let Some(t) = self.part {
            let now = Instant::now();
            self.parts.push((name, now - t));
            self.part = Some(now);
        }
    }

    /// The frame ends: kept, and the numbers drawn.
    pub(super) fn end(&mut self, ctx: &egui::Context, shown: impl FnOnce() -> String) {
        let Some(start) = self.start.take() else { return };
        let now = Instant::now();
        if now - start >= SLOW {
            let why = self.sched.zip(sched()).map(|(a, b)| sched_text(a, b, now - start)).unwrap_or_default();
            log_slow(now - start, &format!("{}{why}", shown()), &self.parts);
        }
        if !self.on {
            return;
        }
        if !self.startup_done {
            self.startup_done = true;
            startup_mark("1re image (update)");
            eprintln!("{}", startup_summary());
        }
        let causes = ctx.repaint_causes().iter().map(|c| format!("{}:{} {}", short(c.file), c.line, c.reason)).collect();
        self.frames.push_back(Frame { at: now, took: now - start, parts: std::mem::take(&mut self.parts), causes });
        while self.frames.front().is_some_and(|f| now - f.at > WINDOW) {
            self.frames.pop_front();
        }
        let text = self.summary();
        // also on stderr, every window: readable when the corner is hidden, and by a script
        if self.logged.is_none_or(|t| now - t >= WINDOW) {
            self.logged = Some(now);
            eprintln!("[florm profile]\n{text}");
        }
        paint(ctx, text);
    }

    fn summary(&self) -> String {
        let n = self.frames.len().max(1);
        let secs = WINDOW.as_secs_f32();
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        let total: Duration = self.frames.iter().map(|f| f.took).sum();
        let worst = self.frames.iter().map(|f| f.took).max().unwrap_or_default();
        let mut lines = vec![format!(
            "{:.0} img/s · {:.2} ms moy. · {:.1} ms max · CPU UI {:.0} %",
            self.frames.len() as f32 / secs,
            ms(total) / n as f32,
            ms(worst),
            100.0 * total.as_secs_f32() / secs
        )];
        // the parts, the most costly first
        let mut parts: HashMap<&str, Duration> = HashMap::new();
        for f in &self.frames {
            for (k, d) in &f.parts {
                *parts.entry(k).or_default() += *d;
            }
        }
        let mut parts: Vec<_> = parts.into_iter().collect();
        parts.sort_by(|a, b| b.1.cmp(&a.1));
        for (k, d) in parts.iter().take(8) {
            lines.push(format!("  {k:<14} {:>6.2} ms", ms(*d) / n as f32));
        }
        // what asked for the frames (none: an input, a key or the mouse)
        let mut causes: HashMap<&str, usize> = HashMap::new();
        for f in &self.frames {
            if f.causes.is_empty() {
                *causes.entry("(entrée : clavier, souris…)").or_default() += 1;
            }
            for c in &f.causes {
                *causes.entry(c).or_default() += 1;
            }
        }
        let mut causes: Vec<_> = causes.into_iter().collect();
        causes.sort_by(|a, b| b.1.cmp(&a.1));
        lines.push("redessiné par :".into());
        for (c, k) in causes.iter().take(6) {
            lines.push(format!("  {k:>4}× {c}"));
        }
        lines.join("\n")
    }
}

/// A slow frame, one line in `slow-frames.log` of the data folder (kept under 200 KB).
fn log_slow(took: Duration, shown: &str, parts: &[(&'static str, Duration)]) {
    use std::io::Write;
    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
    let dir = crate::config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("slow-frames.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 200_000) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    let since = PROCESS_START.get().map_or(0.0, |t| t.elapsed().as_secs_f32());
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let day = secs % 86_400;
    let clock = format!("{:02}:{:02}:{:02} UTC", day / 3600, day / 60 % 60, day % 60);
    let mut line = format!("{clock} (+{since:.0} s) {shown}, image {:.0} ms :", ms(took));
    for (k, d) in parts.iter().filter(|(_, d)| *d >= Duration::from_millis(5)) {
        line.push_str(&format!(" {k} {:.0} ms,", ms(*d)));
    }
    eprintln!("[florm lent] {line}");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}", line.trim_end_matches(','));
    }
}

/// The steps of the startup: how long each took, and the total since the process started.
fn startup_summary() -> String {
    let steps = STARTUP.lock().map(|v| v.clone()).unwrap_or_default();
    let Some(&t0) = PROCESS_START.get() else { return String::new() };
    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
    let mut lines = vec!["[florm startup]".to_string()];
    let mut prev = t0;
    for (name, at) in &steps {
        lines.push(format!("  {name:<22} {:>7.1} ms", ms(at.saturating_duration_since(prev))));
        prev = *at;
    }
    lines.push(format!("  {:<22} {:>7.1} ms", "total", ms(prev.saturating_duration_since(t0))));
    lines.join("\n")
}

fn paint(ctx: &egui::Context, text: String) {
    {
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, egui::Id::unique("florm_profile")));
        let font = egui::FontId::monospace(11.0);
        let galley = p.layout_no_wrap(text, font, egui::Color32::WHITE);
        let screen = ctx.content_rect();
        let at = egui::pos2(screen.right() - galley.size().x - 16.0, screen.bottom() - galley.size().y - 40.0);
        let bg = egui::Rect::from_min_size(at, galley.size()).expand(6.0);
        p.rect_filled(bg, 4.0, egui::Color32::from_black_alpha(200));
        p.galley(at, galley, egui::Color32::WHITE);
    }
}

/// `src/app/panels.rs` from the path the compiler gave.
fn short(file: &str) -> &str {
    file.find("src/").map_or(file, |i| &file[i..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slow frame leaves a line saying what was shown and which parts took the time.
    #[test]
    fn a_slow_frame_is_logged_with_its_parts() {
        let _lock = crate::config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("florm_slow_{}", std::process::id()));
        std::env::set_var("FLORM_CONFIG", &dir);
        let parts = [("jobs", Duration::from_millis(2)), ("centre", Duration::from_millis(180))];
        log_slow(Duration::from_millis(182), "Git", &parts);
        let text = std::fs::read_to_string(dir.join("data/slow-frames.log")).unwrap();
        std::env::remove_var("FLORM_CONFIG");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("Git, image 182 ms : centre 180 ms"), "{text}");
        assert!(!text.contains("jobs"), "the small parts are left out: {text}");
    }

    /// A slow frame says whether the time went to Florm's work, to waiting for a processor, or
    /// to being blocked.
    #[test]
    fn a_slow_frame_says_where_the_time_went() {
        let a = Sched { run_ns: 0, wait_ns: 0, majflt: 0 };
        let b = Sched { run_ns: 20_000_000, wait_ns: 300_000_000, majflt: 2 };
        let t = sched_text(a, b, Duration::from_millis(360));
        assert_eq!(t, " [calcul 20 ms, attente du processeur 300 ms, bloqué 40 ms, 2 lectures de mémoire sur disque]");
        #[cfg(target_os = "linux")]
        assert!(sched().is_some(), "the kernel numbers are read");
    }
}
