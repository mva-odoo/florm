//! What Claude did, shown beside the files: the words « changé par Claude » above a file it
//! changed, and its conversations as rows of their project in the tree.

use super::*;
use hub::ListAct;
use crate::claude_term;

/// What the words « changé par Claude » above a file ask for.
pub(in crate::app) enum FileAct {
    Open(PathBuf),
    Undo(PathBuf),
}

impl App {
    /// The files the conversations changed (each once), the oldest first.
    pub(in crate::app) fn claude_changed_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        for c in std::iter::once(&self.claude).chain(self.claude_others.iter()) {
            for p in &c.changed {
                if !v.contains(p) {
                    v.push(p.clone());
                }
            }
        }
        v
    }

    /// At the right of the tab strip, when the file shown was changed by Claude:
    /// « changé par Claude · ‹ 2 / 3 › · ↺ annuler ». Takes its room from `row`.
    pub(in crate::app) fn claude_file_bar(&self, ui: &mut egui::Ui, row: &mut egui::Rect, tc: &crate::highlight::TabColors) -> Option<FileAct> {
        let path = self.docs.get(self.active).filter(|d| d.view == document::View::Text)?.path.clone()?;
        let files = self.claude_changed_files();
        let k = files.iter().position(|p| *p == path)?;
        let n = files.len();
        let font = egui::FontId::proportional(12.0);
        let color = tc.text_inactive;
        let mut act = None;
        let w = 290.0_f32.min(row.width() * 0.5);
        let r = egui::Rect::from_min_max(egui::pos2(row.max.x - w, row.min.y), row.max);
        row.max.x -= w;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(10.0);
                let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).font(font.clone()).color(color)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                let undo = link(ui, t!("↺ annuler", "↺ undo"));
                if undo.on_hover_text(t!("Remettre ce fichier comme au dernier commit (demande d'abord)", "Put this file back as in the last commit (asks first)")).clicked() {
                    act = Some(FileAct::Undo(path.clone()));
                }
                ui.label(RichText::new("·").font(font.clone()).color(color));
                if n > 1 && link(ui, "›").on_hover_text(t!("Le fichier suivant changé par Claude", "The next file changed by Claude")).clicked() {
                    act = Some(FileAct::Open(files[(k + 1) % n].clone()));
                }
                ui.label(RichText::new(format!("{} / {n}", k + 1)).font(font.clone()).color(color));
                if n > 1 && link(ui, "‹").on_hover_text(t!("Le fichier précédent changé par Claude", "The previous file changed by Claude")).clicked() {
                    act = Some(FileAct::Open(files[(k + n - 1) % n].clone()));
                }
                ui.label(RichText::new(t!("changé par Claude ·", "changed by Claude ·")).font(font.clone()).color(color));
            });
        });
        act
    }

    pub(in crate::app) fn claude_file_act(&mut self, a: FileAct) {
        match a {
            FileAct::Open(p) => {
                self.open_path(p);
            }
            FileAct::Undo(p) => {
                let Some(repo) = self.repo_for(&p) else {
                    self.set_error(t!("Ce fichier n'est pas dans un dépôt Git : rien à quoi revenir", "This file is not in a Git repository: nothing to go back to"));
                    return;
                };
                let rel = p.strip_prefix(&repo).unwrap_or(&p).to_string_lossy().into_owned();
                let new = self.git.map.get(&p) == Some(&'?');
                let (msg, cmd) = if new {
                    (tf!("Supprimer « {rel} », que Claude a créé ?", "Delete “{rel}”, which Claude made?"), vec!["clean".to_string(), "-f".into(), "--".into(), rel.clone()])
                } else {
                    (
                        tf!("Remettre « {rel} » comme au dernier commit ?\n\nToutes ses modifications non commitées sont perdues, celles de Claude comme les tiennes.", "Put “{rel}” back as in the last commit?\n\nAll its uncommitted changes are lost, Claude's as well as yours."),
                        vec!["restore".to_string(), "--source=HEAD".into(), "--staged".into(), "--worktree".into(), "--".into(), rel.clone()],
                    )
                };
                self.confirm = Some(Confirm::Git { title: t!("Annuler les changements", "Undo the changes").into(), msg, yes: t!("Oui, annuler", "Yes, undo").into(), label: "restore".into(), cmds: vec![cmd], alt: None, at: Some(repo) });
            }
        }
    }
}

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
    /// The repository of the conversation `uid` and its last `git status` (None: not in a Git
    /// repository).
    pub(in crate::app) fn claude_repo_status(&self, uid: u64) -> Option<(PathBuf, &git::Status)> {
        let c = self.all_convs().find(|c| c.tab == Some(uid))?;
        let repo = self.repo_for(c.dir.as_deref()?)?;
        let st = self.git.scan.statuses.get(&repo)?.as_ref().ok()?;
        Some((repo, st))
    }

    /// At the right of the conversation `uid`, when it works in a Git repository: the review of
    /// what is not committed there. Every file's diff one under the other (each block can be
    /// undone, a click on a line opens the file there), the commit under them.
    pub(in crate::app) fn claude_changes_ui(&mut self, ui: &mut egui::Ui, uid: u64) -> Option<ListAct> {
        let (repo, st) = self.claude_repo_status(uid)?;
        let weak = ui.visuals().weak_text_color();
        // what the diff was read for: read again when a file or its lines + / − change
        let stamp = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for e in &st.entries {
                (&e.path, e.x, e.y, st.unstaged_stats.get(&e.path), st.staged_stats.get(&e.path)).hash(&mut h);
            }
            h.finish()
        };
        let (n, (adds, dels)) = (
            st.entries.len(),
            st.entries.iter().fold((0u32, 0u32), |(a, d), e| {
                let s = |m: &HashMap<String, (Option<u32>, Option<u32>)>| m.get(&e.path).copied().unwrap_or((Some(0), Some(0)));
                let ((a1, d1), (a2, d2)) = (s(&st.unstaged_stats), s(&st.staged_stats));
                (a + a1.unwrap_or(0) + a2.unwrap_or(0), d + d1.unwrap_or(0) + d2.unwrap_or(0))
            }),
        );
        let stale = self.claude_review.as_ref().is_none_or(|r| r.repo != repo || (r.stamp != stamp && r.asked != stamp));
        if stale {
            self.claude_review_load(repo.clone(), stamp);
        }
        let mut act = None;
        // what Claude said of these changes (`florm-review`), read again when its file changes
        let review_file = self.all_convs().find(|c| c.tab == Some(uid)).and_then(|c| c.term_file.as_deref()).map(claude_term::review_of);
        if let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo) {
            let when = review_file.as_deref().and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
            if when != r.proposal.as_ref().map(|p| p.0) {
                let read = review_file.as_deref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<claude_term::Proposal>(&t).ok());
                r.proposal = when.zip(read);
                r.answered.clear();
            }
        }
        // its header, as high as the bar of the conversation: how many files, their lines + −
        let size = egui::vec2(ui.available_width(), TAB_STRIP_H);
        let header = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add_space(12.0);
            let label = if n == 1 { t!("Revue · 1 fichier", "Review · 1 file").to_string() } else { tf!("Revue · {n} fichiers", "Review · {n} files") };
            ui.label(RichText::new(label).size(12.0).color(weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("−{dels}")).size(12.0).color(crate::highlight::red()));
                ui.label(RichText::new(format!("+{adds}")).size(12.0).color(crate::highlight::green()));
            });
        });
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().hline(ui.clip_rect().x_range(), header.response.rect.bottom(), line);
        let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo) else { return None };
        // the commit, under the diffs
        let mut commit = false;
        let mut suggest = false;
        egui::Panel::bottom(egui::Id::unique("claude_review_commit").with(uid)).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(10))).show_separator_line(true).show(ui, |ui| {
            crate::input::add(
                ui,
                egui::TextEdit::multiline(&mut r.msg).desired_rows(2).desired_width(f32::INFINITY).hint_text(t!("Message de commit", "Commit message")),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let tip = t!("Claude propose un message d'après ces changements", "Claude suggests a message from these changes");
                if ui.add_enabled(!r.suggesting, egui::Button::new(if r.suggesting { t!("✨ Claude écrit…", "✨ Claude writes…") } else { t!("✨ Proposer", "✨ Suggest") })).on_hover_text(tip).clicked() {
                    suggest = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = !r.msg.trim().is_empty();
                    let tip = t!("Commit de tous ces changements, nouveaux fichiers compris", "Commit all these changes, new files included");
                    if ui.add_enabled(ok, egui::Button::new(t!("Commit", "Commit"))).on_hover_text(tip).clicked() {
                        commit = true;
                    }
                });
            });
        });
        // what it does, the choices to confirm (a click answers Claude), what was not checked
        let mut answer = None;
        if let Some((_, p)) = &r.proposal {
            let warn_c = crate::highlight::yellow();
            let about = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.3).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    if !p.summary.is_empty() {
                        ui.label(RichText::new(&p.summary).size(13.5).strong());
                    }
                    for (k, h) in p.hypotheses.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("?").strong().color(warn_c));
                            ui.label(RichText::new(h).size(13.0));
                            if r.answered.contains(&k) {
                                ui.label(RichText::new(t!("✓ répondu", "✓ answered")).size(12.0).color(crate::highlight::green()));
                            } else {
                                for yes in [true, false] {
                                    if ui.small_button(if yes { t!("Oui", "Yes") } else { t!("Non", "No") }).clicked() {
                                        r.answered.insert(k);
                                        let word = if yes { t!("oui", "yes") } else { t!("non", "no") };
                                        answer = Some(tf!("« {h} » : {word}.", "“{h}”: {word}."));
                                    }
                                }
                            }
                        });
                    }
                    for u in &p.unverified {
                        ui.label(RichText::new(tf!("Non vérifié : {u}", "Not checked: {u}")).size(12.5).color(weak));
                    }
                });
            });
            ui.painter().hline(ui.clip_rect().x_range(), about.response.rect.bottom(), line);
        }
        let mut click = None;
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 4, right: 0, top: 4, bottom: 0 })).show(ui, |ui| match &r.lines {
            None => {
                ui.add_space(10.0);
                spinner(ui);
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(crate::highlight::red()));
            }
            Some(Ok(d)) => {
                let (lines, files) = &**d;
                ui.style_mut().text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.0));
                let hunk: &[crate::history::DiffButton] = &[(t!("Annuler", "Undo"), t!("Annuler ce bloc dans le fichier", "Undo this block in the file"), crate::history::DiffAct::Discard)];
                let file: &[crate::history::DiffButton] = &[
                    (t!("Ouvrir", "Open"), t!("Ouvrir le fichier", "Open the file"), crate::history::DiffAct::Open),
                    (t!("Annuler", "Undo"), t!("Annuler tous les changements de ce fichier", "Undo all the changes of this file"), crate::history::DiffAct::Discard),
                ];
                // each change Claude described, under the « @@ » line of its block
                let mut under: HashMap<usize, Vec<claude_term::Change>> = HashMap::new();
                for c in r.proposal.iter().flat_map(|p| p.1.changes.iter()) {
                    if let Some(i) = hunk_of(lines, files, &c.file, c.line) {
                        under.entry(i).or_default().push(c.clone());
                    }
                }
                let at: HashSet<usize> = under.keys().copied().collect();
                let mut show = |ui: &mut egui::Ui, i: usize| {
                    for c in under.get(&i).into_iter().flatten() {
                        egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 8, top: 2, bottom: 2 }).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if !c.title.is_empty() {
                                ui.label(RichText::new(&c.title).size(13.0).strong());
                            }
                            if !c.why.is_empty() {
                                ui.label(RichText::new(&c.why).size(12.5));
                            }
                            if !c.check.is_empty() {
                                ui.label(RichText::new(tf!("Vérifié : {}", "Checked: {}", c.check)).size(12.0).color(weak));
                            }
                        });
                    }
                };
                let notes = (!at.is_empty()).then(|| crate::history::Notes { at: &at, show: &mut show });
                click = crate::history::stacked_diff_view(ui, lines, files, &mut r.collapsed, &review_id(uid), hunk, file, None, notes);
            }
        });
        let msg = r.msg.trim().to_string();
        if commit {
            r.msg.clear();
            r.proposal = None;
            if let Some(f) = &review_file {
                let _ = std::fs::remove_file(f);
            }
            self.git_seq_at(repo.clone(), "commit", vec![vec!["add".into(), "-A".into()], vec!["commit".into(), "-m".into(), msg]]);
        }
        if suggest {
            self.claude_review_suggest(repo.clone(), uid);
        }
        if let Some(text) = answer {
            self.claude_term_send(text);
        }
        if let Some(c) = click {
            if let Some(a) = self.claude_review_action(&repo, uid, c) {
                act = Some(a);
            }
        }
        act
    }

    /// `git diff HEAD` of `repo` and its new files, on a thread.
    pub(in crate::app) fn claude_review_load(&mut self, repo: PathBuf, stamp: u64) {
        match self.claude_review.as_mut().filter(|r| r.repo == repo) {
            Some(r) => r.asked = stamp,
            None => {
                self.claude_review = Some(Review { repo: repo.clone(), stamp: 0, asked: stamp, text: String::new(), lines: None, collapsed: HashSet::new(), msg: String::new(), suggesting: false, proposal: None, answered: HashSet::new() })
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
        r.lines = Some(result.map(|t| {
            let lines = crate::history::parse_diff(&t);
            let files = crate::history::diff_files(&lines);
            r.text = t;
            std::sync::Arc::new((lines, files))
        }));
    }

    /// A commit message for the changes of `repo`, from Claude, with the wish of the conversation.
    fn claude_review_suggest(&mut self, repo: PathBuf, uid: u64) {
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
    fn claude_review_action(&mut self, repo: &Path, uid: u64, click: crate::history::DiffClick) -> Option<ListAct> {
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
                let chosen = history::selected_lines(&self.egui_ctx, &review_id(uid));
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

/// The id of the diff of the review of conversation `uid` (its lines chosen are kept under it).
fn review_id(uid: u64) -> String {
    format!("claude_review_{uid}")
}

/// The changes reviewed at the right of Claude: their repository, the status they were read for
/// (`stamp`) and the one being read (`asked`), `git diff HEAD` with the new files, its lines and
/// files (None: being read), the files folded, the commit message being written.
pub(in crate::app) struct Review {
    repo: PathBuf,
    stamp: u64,
    asked: u64,
    text: String,
    lines: Option<Result<std::sync::Arc<(Vec<crate::history::DiffLine>, Vec<crate::history::DiffFile>)>, String>>,
    collapsed: HashSet<usize>,
    msg: String,
    suggesting: bool,
    /// What Claude said of them (`florm-review`), with the time of its file, and the hypotheses
    /// already answered.
    proposal: Option<(std::time::SystemTime, claude_term::Proposal)>,
    answered: HashSet<usize>,
}

/// The « @@ » line of the block of `file` holding line `line` of its new version (else its first
/// block).
fn hunk_of(lines: &[crate::history::DiffLine], files: &[crate::history::DiffFile], file: &str, line: usize) -> Option<usize> {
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
