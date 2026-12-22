//! What Claude did, shown beside the files: its changes not looked at yet (in the tree, on the
//! tabs, in the code), and its conversations as rows of their project in the tree.

use super::*;
use hub::ListAct;
use crate::claude_term;

impl App {
    /// The conversations as rows of the projects of the tree (their folder): a row each, and the
    /// word on the folder when closed (it waits for you, works, finished). (folder, row, urgency)
    pub(in crate::app) fn tree_conversations(&self) -> Vec<(PathBuf, crate::sidebar::ProjectRow, u8, (String, Option<Color32>))> {
        use hub::{conv_state, ConvState};
        let accent = self.hl.colors.accent;
        let mut v = Vec::new();
        for c in std::iter::once(&self.claude).chain(self.claude_others.iter()) {
            let Some(dir) = c.dir.clone() else { continue };
            if c.term.is_none() && c.is_empty() {
                continue;
            }
            let (right, color, rank) = match conv_state(c) {
                ConvState::Waiting => (t!("attend", "waiting"), Some(accent), 3),
                ConvState::Working => (t!("écrit…", "writing…"), None, 2),
                ConvState::Done => (t!("✓ fini", "✓ done"), None, 1),
                ConvState::Idle => ("", None, 0),
            };
            let t = conv_title(c);
            let title = if t == "Claude" { t } else { format!("Claude · {t}") };
            let label = (if rank == 2 { format!("✳ {right}") } else { right.to_string() }, color);
            let row = crate::sidebar::ProjectRow { icon: icons::ViewIcon::Claude, title, right: right.to_string(), right_color: color, link: crate::sidebar::ProjectLink::Conversation(c.id) };
            v.push((dir, row, rank, label));
        }
        v
    }
}

impl App {
    /// The repository of the conversation shown last, when something there is not committed.
    fn review_repo(&self) -> Option<PathBuf> {
        if !crate::features::on(crate::features::Feature::Claude) {
            return None;
        }
        let repo = self.repo_for(self.claude.dir.as_deref()?)?;
        let st = self.git.scan.statuses.get(&repo)?.as_ref().ok()?;
        (!st.entries.is_empty()).then_some(repo)
    }

    /// The review of the conversation shown last, None when nothing waits for a commit.
    pub(in crate::app) fn review(&self) -> Option<&Review> {
        self.claude_review.as_ref().filter(|r| r.live)
    }

    /// Reads again the changes and what Claude said of them when they moved.
    pub(in crate::app) fn review_refresh(&mut self) {
        let repo = self.review_repo();
        let Some(repo) = repo else {
            if let Some(r) = self.claude_review.as_mut() {
                r.live = false;
            }
            return;
        };
        // what the diff was read for: read again when a file or its lines + / − change
        let stamp = {
            use std::hash::{Hash, Hasher};
            let st = self.git.scan.statuses.get(&repo).and_then(|s| s.as_ref().ok());
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for (st, e) in st.iter().flat_map(|st| st.entries.iter().map(move |e| (st, e))) {
                (&e.path, e.x, e.y, st.unstaged_stats.get(&e.path), st.staged_stats.get(&e.path)).hash(&mut h);
            }
            self.review_saves.hash(&mut h);
            h.finish()
        };
        if self.claude_review.as_ref().is_none_or(|r| r.repo != repo || (r.stamp != stamp && r.asked != stamp)) {
            self.claude_review_load(repo.clone(), stamp);
        }
        let files: Vec<(String, u32, u32, bool)> = self.git.scan.statuses.get(&repo).and_then(|s| s.as_ref().ok()).map_or(Vec::new(), |st| {
            st.entries
                .iter()
                .map(|e| {
                    let s = |m: &HashMap<String, (Option<u32>, Option<u32>)>| m.get(&e.path).copied().unwrap_or((Some(0), Some(0)));
                    let ((a1, d1), (a2, d2)) = (s(&st.unstaged_stats), s(&st.staged_stats));
                    (e.path.clone(), a1.unwrap_or(0) + a2.unwrap_or(0), d1.unwrap_or(0) + d2.unwrap_or(0), e.x == '?')
                })
                .collect()
        });
        let file = self.claude.term_file.as_deref().map(claude_term::review_of);
        let changed = self.claude.changed.len();
        let Some(r) = self.claude_review.as_mut() else { return };
        r.live = true;
        r.files = files;
        let when = file.as_deref().and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        if when != r.proposal.as_ref().map(|p| p.0) {
            let read = file.as_deref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<claude_term::Proposal>(&t).ok());
            r.proposal = when.zip(read);
            r.answered.clear();
            r.open = None;
            r.listed = None;
        }
        // the changes, one item each; of Claude: in a file it wrote
        if r.listed != Some((r.stamp, changed)) {
            r.listed = Some((r.stamp, changed));
            let by_claude: HashSet<PathBuf> = self.claude.changed.iter().cloned().collect();
            let seen = seen();
            r.items = match &r.lines {
                Some(Ok(d)) => {
                    let p = r.proposal.as_ref().map(|p| p.1.changes.as_slice()).unwrap_or_default();
                    items(&d.0, &d.1, p, |file, key| !by_claude.contains(&r.repo.join(file)) || seen.contains(&key))
                }
                _ => Vec::new(),
            };
            r.seq += 1;
        }
    }

    /// The files with changes of Claude not looked at yet.
    pub(in crate::app) fn review_files(&self) -> HashSet<PathBuf> {
        self.review().map(|r| r.items.iter().flat_map(|i| &i.blocks).filter(|b| !b.seen).map(|b| r.repo.join(&b.file)).collect()).unwrap_or_default()
    }

    /// The lines of document `i` in a change reviewed: true, it waits for a look. Kept with the
    /// document as it is edited, read again once it is as on the disk.
    pub(in crate::app) fn review_marks(&mut self, i: usize) -> HashMap<usize, bool> {
        let Some(d) = self.docs.get_mut(i) else { return HashMap::new() };
        let r = self.claude_review.as_ref().filter(|r| r.live);
        let seq = r.map_or(0, |r| r.seq);
        if d.review_seq != seq && !d.is_dirty() {
            d.review_seq = seq;
            let rel = r.zip(d.path.as_deref()).and_then(|(r, p)| Some((r, p.strip_prefix(&r.repo).ok()?.to_string_lossy().replace('\\', "/"))));
            let lines: Vec<(usize, bool)> = rel
                .map(|(r, rel)| r.items.iter().flat_map(|i| &i.blocks).filter(|b| b.file == rel).flat_map(|b| b.lines.iter().map(|&l| (l, !b.seen))).collect())
                .unwrap_or_default();
            d.set_review_lines(&lines);
        }
        d.review_lines()
    }

    /// The change is looked at: its mark goes everywhere, for good.
    pub(super) fn review_keep(&mut self, keys: &[u64]) {
        mark_seen(keys);
        if let Some(r) = self.claude_review.as_mut() {
            r.listed = None;
        }
        self.review_refresh();
    }

    /// The user saved `path`: what changed in it since the last reading is theirs, already seen.
    pub(in crate::app) fn review_saved(&mut self, path: &Path) {
        self.review_saves += 1;
        if let Some(r) = self.claude_review.as_mut() {
            r.own.insert(path.to_path_buf());
        }
    }

    /// How many changes wait for a look, of how many.
    fn review_count(&self) -> (usize, usize) {
        self.review().map_or((0, 0), |r| (r.items.iter().filter(|i| i.waits()).count(), r.items.len()))
    }

    /// In the bar at the top: « 3 à relire »; a click shows or hides the review beside the files.
    pub(in crate::app) fn review_pill(&mut self, ui: &mut egui::Ui) {
        let (n, total) = self.review_count();
        if total == 0 && self.claude.cards.is_empty() {
            return;
        }
        let accent = self.hl.colors.accent;
        let (text, fill, color) = if n > 0 {
            (tf!("{n} à relire", "{n} to review"), accent, text_on(accent))
        } else {
            (t!("Revue", "Review").to_string(), Color32::TRANSPARENT, ui.visuals().weak_text_color())
        };
        let g = ui.painter().layout_no_wrap(text, crate::icons::semibold(13.0), color);
        let (rect, r) = ui.allocate_exact_size(egui::vec2(g.size().x + 20.0, 26.0), Sense::click());
        let fill = if n == 0 && r.hovered() { ui.visuals().widgets.hovered.weak_bg_fill } else { fill };
        ui.painter().rect_filled(rect, 4.0, fill);
        ui.painter().galley((rect.center() - g.size() / 2.0).round(), g, color);
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!("Les changements de Claude que tu n'as pas encore regardés · clic : afficher ou masquer la revue", "The changes of Claude you did not look at yet · click: show or hide the review"));
        if r.clicked() {
            if self.files_shown() {
                self.review_hidden = !self.review_hidden;
            } else {
                self.review_hidden = false;
                self.show_files();
            }
        }
    }

    /// The review at the right of the files, while something waits there.
    pub(in crate::app) fn review_column(&mut self, ui: &mut egui::Ui) {
        if self.review_hidden || (self.review_count().1 == 0 && self.claude.cards.is_empty()) {
            return;
        }
        let edge = self.hl.edge();
        let fill = self.hl.surfaces().surface;
        let act = egui::Panel::right("review_column")
            .resizable(true)
            .default_size(348.0)
            .size_range(260.0..=700.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(fill))
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter().vline(r.left() + 0.5, r.y_range(), egui::Stroke::new(1.0_f32, edge));
                self.claude_review_ui(ui, true)
            })
            .inner;
        if let Some(a) = act {
            let uid = self.claude.tab.unwrap_or(hub::LISTED);
            self.claude_list_act(a, uid);
        }
    }

    /// `git diff HEAD` of `repo` and its new files, on a thread.
    pub(in crate::app) fn claude_review_load(&mut self, repo: PathBuf, stamp: u64) {
        match self.claude_review.as_mut().filter(|r| r.repo == repo) {
            Some(r) => r.asked = stamp,
            None => {
                // another repository: this review waits, with its remarks
                if let Some(old) = self.claude_review.take() {
                    self.claude_reviews_kept.retain(|r| r.repo != old.repo);
                    self.claude_reviews_kept.push(old);
                }
                if let Some(k) = self.claude_reviews_kept.iter().position(|r| r.repo == repo) {
                    self.claude_review = Some(Review { asked: stamp, ..self.claude_reviews_kept.swap_remove(k) });
                } else {
                self.claude_review = Some(Review {
                    repo: repo.clone(),
                    stamp: 0,
                    asked: stamp,
                    text: String::new(),
                    lines: None,
                    msg: String::new(),
                    suggesting: false,
                    proposal: None,
                    answered: HashMap::new(),
                    tab: 0,
                    wide: false,
                    open: None,
                    remarks: Vec::new(),
                    note_at: None,
                    draft: String::new(),
                    sent: false,
                    excluded: HashSet::new(),
                    journal: Vec::new(),
                    journal_len: 0,
                    journal_loading: false,
                    items: Vec::new(),
                    listed: None,
                    seq: self.review_saves + 1,
                    live: true,
                    own: HashSet::new(),
                    reply: String::new(),
                    diff_open: false,
                    files: Vec::new(),
                })
                }
            }
        }
        self.jobs.spawn(move || {
            let result = crate::app::git_view::worktree_diff(&repo, &["diff", "HEAD"]);
            JobResult::ClaudeReview(repo, stamp, result)
        });
    }

    pub(in crate::app) fn claude_review_loaded(&mut self, repo: PathBuf, stamp: u64, result: Result<String, String>) {
        let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo && r.asked == stamp) else { return };
        r.stamp = stamp;
        let before: Option<HashSet<u64>> = matches!(r.lines, Some(Ok(_))).then(|| r.items.iter().flat_map(|i| &i.blocks).map(|b| b.key).collect());
        r.lines = Some(result.map(|t| {
            let lines = crate::history::parse_diff(&t);
            let files = crate::history::diff_files(&lines);
            r.text = t;
            std::sync::Arc::new((lines, files))
        }));
        // written by the user meanwhile: nothing to look at
        let own = std::mem::take(&mut r.own);
        if let (Some(before), Some(Ok(d)), false) = (before, &r.lines, own.is_empty()) {
            let new: Vec<u64> = items(&d.0, &d.1, &[], |_, _| false).iter().flat_map(|i| &i.blocks).filter(|b| own.contains(&r.repo.join(&b.file)) && !before.contains(&b.key)).map(|b| b.key).collect();
            mark_seen(&new);
        }
    }

    /// A commit message for the changes of `repo`, from Claude, with the wish of the conversation.
    pub(super) fn claude_review_suggest(&mut self, repo: PathBuf, uid: u64) {
        let Some(r) = self.claude_review.as_mut() else { return };
        r.suggesting = true;
        let diff = r.text.clone();
        let wish = self.all_convs().find(|c| c.tab == Some(uid)).and_then(|c| c.wish.clone()).unwrap_or_default();
        self.jobs.spawn(move || {
            let recent = git::stdout(&repo, &["log", "-12", "--format=%s"]).unwrap_or_default();
            let r = claude::commit_message(&repo, &diff, &recent, &wish);
            JobResult::ClaudeReviewMessage(repo, r)
        });
    }

    pub(in crate::app) fn claude_review_message(&mut self, repo: PathBuf, result: Result<String, String>) {
        let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo) else { return };
        r.suggesting = false;
        match result {
            Ok(m) => r.msg = m,
            Err(e) => self.set_error(tf!("Pas de message proposé : {}", "No message suggested: {}", e.lines().next().unwrap_or(""))),
        }
    }

    /// A button or a double click in the review: open the file, or undo a block, some lines or
    /// a whole file (after a confirmation: the change is not in a commit).
    pub(super) fn claude_review_action(&mut self, repo: &Path, click: crate::history::DiffClick) -> Option<ListAct> {
        use crate::history::{self, DiffAct, DiffClick};
        let r = self.claude_review.as_ref()?;
        let text = r.text.clone();
        let (lines, _) = &**r.lines.as_ref()?.as_ref().ok()?;
        let idx = match click {
            DiffClick::Line(i) | DiffClick::Hunk(i, _) | DiffClick::File(i, _) | DiffClick::Lines(i, _) => i,
        };
        let path = history::file_at(&text, idx)?;
        let line = history::target_line(lines, idx);
        let new_file = history::file_patch(&text, idx).is_some_and(|f| f.contains("\n--- /dev/null"));
        let lose = |what: String| tf!("{what}\n\nCe changement n'est pas encore dans un commit : il sera perdu.", "{what}\n\nThis change is not in a commit yet: it will be lost.");
        let delete = || (DiffOp::Delete(repo.join(&path)), lose(tf!("Supprimer le nouveau fichier « {path} » ?", "Delete the new file “{path}”?")));
        let (op, msg) = match click {
            DiffClick::Line(_) | DiffClick::File(_, DiffAct::Open) | DiffClick::Hunk(_, DiffAct::Open) => {
                return Some(ListAct::OpenFileAt(repo.join(&path), line));
            }
            DiffClick::File(..) | DiffClick::Hunk(..) if new_file => delete(),
            DiffClick::File(..) => (
                DiffOp::Git(vec!["restore".into(), "--source=HEAD".into(), "--staged".into(), "--worktree".into(), "--".into(), path.clone()]),
                lose(tf!("Annuler tous les changements de « {path} » ?", "Undo all the changes of “{path}”?")),
            ),
            DiffClick::Lines(..) if new_file => {
                self.set_error(t!("Pour un nouveau fichier, efface ces lignes dans l'éditeur (ou annule tout le fichier).", "For a new file, delete these lines in the editor (or undo the whole file)."));
                return None;
            }
            DiffClick::Lines(..) => {
                let chosen = history::selected_lines(&self.egui_ctx, "claude_review");
                let n = chosen.len();
                let patch = history::lines_patch(&text, idx, &chosen, true)?;
                (DiffOp::Apply { patch, flags: vec!["-R"] }, lose(tf!("Annuler {n} ligne(s) choisie(s) dans « {path} » (vers la ligne {line}) ?", "Undo {n} chosen line(s) in “{path}” (around line {line})?")))
            }
            DiffClick::Hunk(..) => {
                let patch = history::hunk_patch(&text, idx)?;
                (DiffOp::Apply { patch, flags: vec!["-R"] }, lose(tf!("Annuler ce bloc dans « {path} » (vers la ligne {line}) ?", "Undo this block in “{path}” (around line {line})?")))
            }
        };
        self.confirm = Some(Confirm::DiffOp { msg, label: "undo".into(), op, repo: Some(repo.to_path_buf()) });
        None
    }
}

/// The changes reviewed at the right of Claude: their repository, the status they were read for
/// (`stamp`) and the one being read (`asked`), `git diff HEAD` with the new files, its lines and
/// files (None: being read), the files folded, the commit message being written.
pub(in crate::app) struct Review {
    pub(super) repo: PathBuf,
    stamp: u64,
    asked: u64,
    pub(super) text: String,
    pub(super) lines: Option<Result<std::sync::Arc<(Vec<crate::history::DiffLine>, Vec<crate::history::DiffFile>)>, String>>,
    pub(super) msg: String,
    pub(super) suggesting: bool,
    /// What Claude said of them (`florm-review`), with the time of its file, and the hypotheses
    /// already answered (the answer).
    pub(super) proposal: Option<(std::time::SystemTime, claude_term::Proposal)>,
    pub(super) answered: HashMap<usize, String>,
    /// 0: the proposal, 1: the journal; the change unfolded (its key).
    pub(in crate::app) tab: u8,
    /// Shown wide (⇱), the conversation narrower.
    pub(in crate::app) wide: bool,
    pub(super) open: Option<u64>,
    /// The remarks on the lines, the line whose remark is being written and its text, whether the
    /// last ones were sent.
    pub(super) remarks: Vec<review::Remark>,
    pub(super) note_at: Option<String>,
    pub(super) draft: String,
    pub(super) sent: bool,
    /// The files left out of the commit.
    pub(super) excluded: HashSet<String>,
    /// What Claude did for the last request, the size of the file it was read from.
    pub(super) journal: Vec<claude_term::JournalEntry>,
    pub(super) journal_len: u64,
    pub(super) journal_loading: bool,
    /// The changes, and what they were listed for (the diff read, the files of Claude).
    pub(super) items: Vec<Item>,
    listed: Option<(u64, usize)>,
    /// Moves when `items` do: the marks of the documents are read again.
    seq: u64,
    /// Something is not committed in the repository of the conversation shown last.
    pub(super) live: bool,
    /// The files the user saved since the last reading.
    own: HashSet<PathBuf>,
    /// The message to Claude being written under the changes.
    pub(super) reply: String,
    /// The diff of the open change shown beside the files.
    pub(super) diff_open: bool,
    /// The files changed: their lines + and −, whether they are new.
    pub(super) files: Vec<(String, u32, u32, bool)>,
}

/// A block of the diff: its « @@ » line `at`, its lines up to `end`, the lines of the file it
/// adds (from 0), and whether it was looked at.
pub(super) struct Block {
    pub(super) file: String,
    pub(super) at: usize,
    pub(super) end: usize,
    pub(super) key: u64,
    pub(super) lines: Vec<usize>,
    pub(super) seen: bool,
}

/// A change of the review: what Claude said of it, or the blocks of a file it did not describe.
pub(super) struct Item {
    pub(super) change: Option<claude_term::Change>,
    pub(super) blocks: Vec<Block>,
}

impl Item {
    pub(super) fn waits(&self) -> bool {
        self.blocks.iter().any(|b| !b.seen)
    }
    pub(super) fn key(&self) -> u64 {
        self.blocks[0].key
    }
}

/// The blocks of a diff, those Claude described first (one item each), the others by file.
/// `seen`: whether the block of this file and key was looked at.
fn items(lines: &[crate::history::DiffLine], files: &[crate::history::DiffFile], changes: &[claude_term::Change], seen: impl Fn(&str, u64) -> bool) -> Vec<Item> {
    use crate::history::DiffKind;
    use std::hash::{Hash, Hasher};
    let mut blocks: Vec<Block> = Vec::new();
    for (k, f) in files.iter().enumerate() {
        let end = files.get(k + 1).map_or(lines.len(), |n| n.start);
        let hunks: Vec<usize> = (f.start..end).filter(|&i| lines[i].kind == DiffKind::Hunk).collect();
        for (j, &at) in hunks.iter().enumerate() {
            let end = hunks.get(j + 1).copied().unwrap_or(end);
            // what it changes, wherever its lines went in the file
            let mut h = std::collections::hash_map::DefaultHasher::new();
            f.path.hash(&mut h);
            let mut added = Vec::new();
            for l in &lines[at + 1..end] {
                match l.kind {
                    DiffKind::Added => added.extend(l.new.map(|n| n.saturating_sub(1))),
                    DiffKind::Removed => {}
                    _ => continue,
                }
                l.text.hash(&mut h);
            }
            let key = h.finish();
            blocks.push(Block { file: f.path.clone(), at, end, key, lines: added, seen: seen(&f.path, key) });
        }
    }
    let mut out: Vec<Item> = Vec::new();
    for c in changes {
        if let Some(k) = hunk_of(lines, files, &c.file, c.line).and_then(|at| blocks.iter().position(|b| b.at == at)) {
            out.push(Item { change: Some(c.clone()), blocks: vec![blocks.remove(k)] });
        }
    }
    for b in blocks {
        match out.iter_mut().find(|i| i.change.is_none() && i.blocks[0].file == b.file && i.blocks[0].seen == b.seen) {
            Some(i) => i.blocks.push(b),
            None => out.push(Item { change: None, blocks: vec![b] }),
        }
    }
    out
}

/// The changes already looked at (their keys), kept between the sessions: the last ones.
fn seen_file() -> PathBuf {
    config::config_dir().join("reviewed")
}

fn seen() -> HashSet<u64> {
    std::fs::read_to_string(seen_file()).unwrap_or_default().lines().filter_map(|l| u64::from_str_radix(l, 16).ok()).collect()
}

fn mark_seen(keys: &[u64]) {
    const KEPT: usize = 5000;
    let text = std::fs::read_to_string(seen_file()).unwrap_or_default();
    let mut all: Vec<String> = text.lines().map(String::from).collect();
    for k in keys {
        let k = format!("{k:016x}");
        if !all.contains(&k) {
            all.push(k);
        }
    }
    let from = all.len().saturating_sub(KEPT);
    let _ = std::fs::write(seen_file(), all[from..].join("\n") + "\n");
}

/// The « @@ » line of the block of `file` holding line `line` of its new version (else its first
/// block).
pub(super) fn hunk_of(lines: &[crate::history::DiffLine], files: &[crate::history::DiffFile], file: &str, line: usize) -> Option<usize> {
    use crate::history::DiffKind;
    let k = files.iter().position(|f| f.path == file || f.path.ends_with(&format!("/{file}")) || file.ends_with(&format!("/{}", f.path)))?;
    let end = files.get(k + 1).map_or(lines.len(), |n| n.start);
    let (mut first, mut cur) = (None, None);
    for (i, l) in lines.iter().enumerate().take(end).skip(files[k].start) {
        if l.kind == DiffKind::Hunk {
            cur = Some(i);
            first = first.or(cur);
        } else if l.new == Some(line) && l.kind != DiffKind::Meta {
            return cur;
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_keeps_its_key_when_its_lines_move() {
        let diff = |at: usize, new: &str| format!("diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -{at},2 +{at},2 @@\n-a\n+{new}\n b\n");
        let list = |t: &str| {
            let lines = crate::history::parse_diff(t);
            items(&lines, &crate::history::diff_files(&lines), &[], |_, _| false)
        };
        let (a, b, c) = (list(&diff(1, "A")), list(&diff(40, "A")), list(&diff(1, "B")));
        assert_eq!(a[0].key(), b[0].key());
        assert_ne!(a[0].key(), c[0].key());
        assert_eq!((a[0].blocks[0].lines.clone(), b[0].blocks[0].lines.clone()), (vec![0], vec![39]));
        assert!(a[0].waits());
    }

    #[test]
    fn a_change_goes_under_the_block_of_its_line() {
        let text = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n-a\n+A\n b\n@@ -10,2 +10,3 @@\n c\n+d\n e\ndiff --git a/y.rs b/y.rs\n--- a/y.rs\n+++ b/y.rs\n@@ -1 +1 @@\n-q\n+Q\n";
        let lines = crate::history::parse_diff(text);
        let files = crate::history::diff_files(&lines);
        let at = |i: Option<usize>| i.map(|i| lines[i].text.clone());
        assert_eq!(at(hunk_of(&lines, &files, "x.rs", 11)).as_deref(), Some("@@ -10,2 +10,3 @@"));
        assert_eq!(at(hunk_of(&lines, &files, "x.rs", 1)).as_deref(), Some("@@ -1,2 +1,2 @@"));
        // a line it does not know: the first block of the file
        assert_eq!(at(hunk_of(&lines, &files, "src/y.rs", 99)).as_deref(), Some("@@ -1 +1 @@"));
        assert!(hunk_of(&lines, &files, "z.rs", 1).is_none());
    }
}
