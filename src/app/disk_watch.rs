//! Files, folders and repositories changed by another program (an editor, `git commit` in a
//! terminal), checked on a thread of their own. The window is woken only when something changed:
//! it used to draw a frame every 2 s just to start the check, even with nothing to show.

use super::*;
use std::sync::{Arc, Mutex, Weak};

/// What the thread checks, kept up to date by the window at each of its frames.
#[derive(Default)]
pub(super) struct WatchInput {
    watched: Vec<crate::sidebar::Watched>,
    repos: Vec<PathBuf>,
    known: HashMap<PathBuf, Vec<Option<std::time::SystemTime>>>,
    files: Vec<(u64, std::time::SystemTime, PathBuf)>,
    every: Duration,
    /// Checked at the next turn of the thread (coming back to the window, files changed by Claude).
    now: bool,
}

pub(super) type SharedWatch = Arc<Mutex<WatchInput>>;

impl WatchState {
    /// The disk checked within a fraction of a second.
    pub(super) fn check_soon(&self) {
        self.input.lock().unwrap_or_else(|e| e.into_inner()).now = true;
    }
}

impl App {
    /// What the disk thread checks, every `every`; the thread started at the first call.
    pub(super) fn disk_watch(&mut self, every: Duration) {
        let watched = self.tree.as_ref().map(|t| t.watched()).unwrap_or_default();
        let files = self.docs.iter().filter_map(|d| Some((d.uid, d.mtime?, d.path.clone()?))).collect();
        {
            let mut i = self.watch.input.lock().unwrap_or_else(|e| e.into_inner());
            i.watched = watched;
            i.repos.clone_from(&self.repos);
            i.known.clone_from(&self.watch.git_stamps);
            i.files = files;
            i.every = every;
        }
        if !self.watch.started {
            self.watch.started = true;
            let (input, send) = (Arc::downgrade(&self.watch.input), self.jobs.sender());
            crate::os::spawn_named("disk-watch", move || run(input, send));
        }
    }
}

/// The thread: stops with the window (its input dropped).
fn run(input: Weak<Mutex<WatchInput>>, send: impl Fn(JobResult)) {
    let mut last = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let Some(input) = input.upgrade() else { return };
        let (watched, repos, known, files) = {
            let mut i = input.lock().unwrap_or_else(|e| e.into_inner());
            if !i.now && last.elapsed() < i.every {
                continue;
            }
            i.now = false;
            (i.watched.clone(), i.repos.clone(), i.known.clone(), i.files.clone())
        };
        drop(input);
        last = Instant::now();
        // the dates of the files open, of the repositories and of the folders shown in the tree
        let dirs = crate::sidebar::scan(watched);
        let stamps: Vec<_> = repos.into_iter().map(|r| {
            let st = git::stamp(&r);
            (r, st)
        }).collect();
        let files: Vec<_> = files.into_iter().map(|(uid, seen, p)| (uid, seen, std::fs::metadata(&p).and_then(|m| m.modified()).map_err(|e| e.kind()))).collect();
        let changed = !dirs.is_empty()
            || stamps.iter().any(|(r, st)| known.get(r) != Some(st))
            || files.iter().any(|(_, seen, now)| now.as_ref().ok() != Some(seen));
        // nothing changed (most of the time): the window sleeps on
        if changed {
            send(JobResult::DiskCheck { dirs, stamps, files });
        }
    }
}
