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
        let conv = self.claude.id;
        if self.claude_review.as_ref().is_none_or(|r| r.repo != repo || r.conv != conv || (r.stamp != stamp && r.asked != stamp)) {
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
        // each conversation has its own review: without the files only the others changed
        let others: HashSet<PathBuf> = self.claude_others.iter().flat_map(|c| &c.changed).filter(|p| !self.claude.changed.contains(p)).cloned().collect();
        let changed = (self.claude.changed.len(), others.len());
        let Some(r) = self.claude_review.as_mut() else { return };
        let when = file.as_deref().and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        if when != r.proposal.as_ref().map(|p| p.0) {
            let read = file.as_deref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<claude_term::Proposal>(&t).ok());
            r.proposal = when.zip(read);
            r.answered.clear();
            r.open = None;
            r.listed = None;
        }
        let told: HashSet<&str> = r.proposal.iter().flat_map(|p| &p.1.changes).map(|c| c.file.as_str()).collect();
        let mine = |file: &str| told.contains(file) || !others.contains(&r.repo.join(file));
        let all = files.len();
        r.files = files.into_iter().filter(|f| mine(&f.0)).collect();
        r.partial = r.files.len() < all;
        r.live = !r.files.is_empty();
        // the changes, one item each; of Claude: in a file it wrote
        if r.listed != Some((r.stamp, changed)) {
            r.listed = Some((r.stamp, changed));
            let by_claude: HashSet<PathBuf> = self.claude.changed.iter().cloned().collect();
            let seen = seen();
            r.items = match &r.lines {
                Some(Ok(d)) => {
                    let p = r.proposal.as_ref().map(|p| p.1.changes.as_slice()).unwrap_or_default();
                    let mut v = items(&d.0, &d.1, p, |file, key| !by_claude.contains(&r.repo.join(file)) || seen.contains(&key));
                    v.retain(|i| mine(&i.blocks[0].file));
                    v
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

    /// In the bar at the top: « 3 à relire »; a click goes to the conversation, its review beside it.
    pub(in crate::app) fn review_pill(&mut self, ui: &mut egui::Ui) {
        let (n, total) = self.review_count();
        if self.showing(document::View::Claude) || (total == 0 && self.claude.cards.is_empty()) {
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
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!("Les changements de Claude que tu n'as pas encore regardés · clic : la conversation et sa revue", "The changes of Claude you did not look at yet · click: the conversation and its review"));
        if r.clicked() {
            self.claude_go_to(self.claude.id);
        }
    }

    /// `git diff HEAD` of `repo` and its new files, on a thread.
    pub(in crate::app) fn claude_review_load(&mut self, repo: PathBuf, stamp: u64) {
        let conv = self.claude.id;
        match self.claude_review.as_mut().filter(|r| r.repo == repo && r.conv == conv) {
            Some(r) => r.asked = stamp,
            None => {
                // another conversation or repository: this review waits, with its remarks
                let open: HashSet<u64> = self.all_convs().map(|c| c.id).collect();
                self.claude_reviews_kept.extend(self.claude_review.take());
                self.claude_reviews_kept.retain(|r| open.contains(&r.conv));
                if let Some(k) = self.claude_reviews_kept.iter().position(|r| r.repo == repo && r.conv == conv) {
                    self.claude_review = Some(Review { asked: stamp, ..self.claude_reviews_kept.swap_remove(k) });
                } else {
                self.claude_review = Some(Review {
                    conv,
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
                    files: Vec::new(),
                    partial: false,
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
        // the conversation it was read for may not be the one shown any more
        let Some(r) = self.claude_review.iter_mut().chain(&mut self.claude_reviews_kept).find(|r| r.repo == repo && r.asked == stamp && r.stamp != stamp) else { return };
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
        // the diff of its files only
        let mine = |d: &&str| r.files.iter().any(|f| d.lines().next().is_some_and(|l| l.ends_with(&format!(" b/{}", f.0))));
        let diff = if r.partial { r.text.split_inclusive('\n').fold(Vec::<String>::new(), |mut v, l| {
            if l.starts_with("diff --git ") || v.is_empty() {
                v.push(String::new());
            }
            v.last_mut().unwrap().push_str(l);
            v
        }).iter().map(String::as_str).filter(mine).collect() } else { r.text.clone() };
        let conv = r.conv;
        let wish = self.all_convs().find(|c| c.tab == Some(uid)).and_then(|c| c.wish.clone()).unwrap_or_default();
        self.jobs.spawn(move || {
            let recent = git::stdout(&repo, &["log", "-12", "--format=%s"]).unwrap_or_default();
            let r = claude::commit_message(&repo, &diff, &recent, &wish);
            JobResult::ClaudeReviewMessage(repo, conv, r)
        });
    }

    pub(in crate::app) fn claude_review_message(&mut self, repo: PathBuf, conv: u64, result: Result<String, String>) {
        // the conversation shown may be another one by now
        let Some(r) = self.claude_review.iter_mut().chain(&mut self.claude_reviews_kept).find(|r| r.repo == repo && r.conv == conv) else { return };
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
    /// The conversation it is of (`ClaudeUi::id`).
    pub(super) conv: u64,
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
    listed: Option<(u64, (usize, usize))>,
    /// Moves when `items` do: the marks of the documents are read again.
    seq: u64,
    /// Something is not committed in the repository of the conversation shown last.
    pub(super) live: bool,
    /// The files the user saved since the last reading.
    own: HashSet<PathBuf>,
    /// The files changed: their lines + and −, whether they are new.
    pub(super) files: Vec<(String, u32, u32, bool)>,
    /// Others are changed in the repository, by other conversations.
    pub(super) partial: bool,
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

    /// Two conversations in a repository: each reviews its files, and those nobody claims.
    #[test]
    fn each_conversation_has_its_own_review() {
        let dir = std::env::temp_dir().join(format!("florm_reviews_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(dir.join("settings.toml"), "check_updates = false\nlsp = false\n").unwrap();
        let _lock = config::TEST_CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("FLORM_CONFIG", &dir);
        crate::os::command("git").args(["init", "-q"]).current_dir(&repo).status().unwrap();
        for f in ["a.rs", "b.rs", "both.rs", "shell.rs"] {
            std::fs::write(repo.join(f), "x\n").unwrap();
        }
        let mut app = App::with_ctx(&egui::Context::default(), None);
        app.repos = vec![repo.clone()];
        app.git.scan.statuses.insert(repo.clone(), git::status(&repo));
        app.claude = app.claude_fresh(Some(1));
        app.claude.dir = Some(repo.clone());
        app.claude.changed = vec![repo.join("a.rs"), repo.join("both.rs")];
        let mut other = app.claude_fresh(Some(LISTED));
        other.dir = Some(repo.clone());
        other.changed = vec![repo.join("b.rs"), repo.join("both.rs")];
        app.claude_others.push(other);
        let files = |app: &mut App| {
            app.review_refresh();
            let r = app.review().unwrap();
            (r.files.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), r.partial)
        };
        assert_eq!(files(&mut app), (vec!["a.rs".into(), "both.rs".into(), "shell.rs".into()], true));
        app.claude_review.as_mut().unwrap().msg = "mine".into();
        std::mem::swap(&mut app.claude, &mut app.claude_others[0]);
        assert_eq!(files(&mut app), (vec!["b.rs".into(), "both.rs".into(), "shell.rs".into()], true));
        assert_eq!(app.claude_review.as_ref().unwrap().msg, "");
        // back to the first: its message is still there
        std::mem::swap(&mut app.claude, &mut app.claude_others[0]);
        files(&mut app);
        assert_eq!(app.claude_review.as_ref().unwrap().msg, "mine");
        let _ = std::fs::remove_dir_all(&dir);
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
