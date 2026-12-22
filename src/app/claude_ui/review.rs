//! The review of what is not committed in the repository of the conversation, beside the files and
//! beside Claude: one change after the other (the open one says why, the others are a line), each
//! waiting until it is kept; then what Claude asks, the commands it hands over, the commit, a
//! message to it. Beside Claude, the diff of the open change too (a click on a line leaves a
//! remark) and the journal of what it did.

use super::*;
use crate::claude_term::{self, JournalKind};
use crate::history::{DiffKind, DiffLine};
use hub::ListAct;
use side::{Block, Item};

/// What a click in the review asks, done once the review is no longer borrowed.
enum Act {
    Open(String, usize),
    Send(String),
    /// Looked at: these blocks, and the change to go to next.
    Keep(Vec<u64>),
    Undo(usize),
    /// Several blocks of a file (their « @@ » lines), or every change (None).
    UndoMany(Option<Vec<usize>>),
    Commit(String, Option<Vec<String>>),
    Suggest,
}

/// A remark of the user on a line of the diff, sent to Claude with the others.
#[derive(Clone)]
pub(in crate::app) struct Remark {
    key: String,
    file: String,
    line: usize,
    code: String,
    text: String,
}

/// « +1:30 »: minutes and seconds since the request.
fn since(s: i64) -> String {
    format!("+{}:{:02}", s / 60, s % 60)
}

/// A button of the review; `main`: what is expected, in the color of what waits.
fn btn(ui: &mut egui::Ui, text: &str, main: Option<Color32>) -> egui::Response {
    let color = main.map_or(ui.visuals().text_color(), text_on);
    let g = ui.painter().layout_no_wrap(text.to_string(), icons::semibold(13.0), color);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(g.size().x + 24.0, 28.0), Sense::click());
    let v = ui.visuals();
    let line = icons::mix(v.panel_fill, v.text_color(), 0.28);
    let fill = match main {
        Some(c) => if r.hovered() { icons::mix(c, Color32::WHITE, 0.15) } else { c },
        None if r.hovered() => v.widgets.hovered.weak_bg_fill,
        None => Color32::TRANSPARENT,
    };
    ui.painter().rect(rect, 4.0, fill, egui::Stroke::new(1.0, main.unwrap_or(line)), egui::StrokeKind::Inside);
    ui.painter().galley((rect.center() - g.size() / 2.0).round(), g, color);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A part of the review, a line above it.
fn part<T>(ui: &mut egui::Ui, fill: Color32, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    let r = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(16, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        add(ui)
    });
    ui.painter().hline(r.response.rect.x_range(), r.response.rect.top() + 0.5, line);
    r.inner
}

fn title(ui: &mut egui::Ui, text: &str) {
    let c = ui.visuals().text_color();
    ui.label(RichText::new(text).font(icons::semibold(13.0)).color(c));
}

/// Where the change is: « panes.rs, lignes 12 à 20 », and its first line (from 1).
fn place(b: &Block, lines: &[DiffLine]) -> (String, usize) {
    let name = b.file.rsplit('/').next().unwrap_or(&b.file);
    match (b.lines.first(), b.lines.last()) {
        (Some(a), Some(z)) if a != z => (tf!("{name}, lignes {} à {}", "{name}, lines {} to {}", a + 1, z + 1), a + 1),
        (Some(a), _) => (tf!("{name}, ligne {}", "{name}, line {}", a + 1), a + 1),
        _ => {
            let l = lines.get(b.at + 1..b.end).into_iter().flatten().find_map(|l| l.new).unwrap_or(1);
            (tf!("{name}, ligne {l}", "{name}, line {l}"), l)
        }
    }
}

impl App {
    /// The review; `files`: beside the files (the code is there), else beside the conversation.
    pub(in crate::app) fn claude_review_ui(&mut self, ui: &mut egui::Ui, files: bool) -> Option<ListAct> {
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        let accent = self.hl.colors.accent;
        let mut review = self.claude_review.take().filter(|r| r.live);
        let mut acts: Vec<Act> = Vec::new();
        if let Some(r) = review.as_mut() {
            self.journal_refresh(r);
            header(ui, r, files);
        }
        if files {
            egui::Panel::bottom("review_reply").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 12))).show(ui, |ui| {
                let r = ui.max_rect().expand2(egui::vec2(16.0, 12.0));
                ui.painter().hline(r.x_range(), r.top() + 0.5, ui.visuals().widgets.noninteractive.bg_stroke);
                ui.label(RichText::new(t!("Répondre à Claude", "Answer Claude")).weak());
                let mut draft = review.as_mut().map(|r| std::mem::take(&mut r.reply)).unwrap_or_default();
                let te = crate::input::add(ui, egui::TextEdit::singleline(&mut draft).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 8)));
                if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !draft.trim().is_empty() {
                    acts.push(Act::Send(std::mem::take(&mut draft).trim().to_string()));
                }
                if let Some(r) = review.as_mut() {
                    r.reply = draft;
                }
            });
        }
        egui::ScrollArea::vertical().id_salt(("claude_review", files)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(r) = review.as_mut() {
                if r.tab == 1 && !files {
                    let v = ui.visuals();
                    let (weak, fg) = (v.weak_text_color(), v.text_color());
                    part(ui, Color32::TRANSPARENT, |ui| journal_ui(ui, r, weak, fg));
                    return;
                }
                match &r.lines {
                    None => {
                        part(ui, Color32::TRANSPARENT, spinner);
                    }
                    Some(Err(e)) => {
                        let e = e.clone();
                        part(ui, Color32::TRANSPARENT, |ui| ui.label(RichText::new(e).color(err())));
                    }
                    Some(Ok(d)) => {
                        let d = d.clone();
                        changes_ui(ui, r, &d.0, files, accent, &mut acts);
                        questions_ui(ui, r, &mut acts);
                    }
                }
            }
            if !self.claude.cards.is_empty() {
                part(ui, Color32::TRANSPARENT, |ui| self.claude_cards_ui(ui, !files));
            }
            if let Some(r) = review.as_mut().filter(|r| matches!(r.lines, Some(Ok(_)))) {
                // beside the files: once everything is looked at
                if !files || !r.items.iter().any(Item::waits) {
                    commit_ui(ui, r, accent, &mut acts);
                }
            }
        });
        let (repo, files_changed) = match &review {
            Some(r) => (r.repo.clone(), r.files.clone()),
            None => (PathBuf::new(), Vec::new()),
        };
        let had = review.is_some();
        if had {
            self.claude_review = review;
        }
        let uid = self.claude.tab.unwrap_or(hub::LISTED);
        let review_file = self.claude.term_file.as_deref().map(claude_term::review_of);
        let mut out = None;
        for a in acts {
            match a {
                Act::Open(file, line) => out = Some(ListAct::OpenFileAt(repo.join(file), line)),
                Act::Send(text) => {
                    self.claude_term_send(text);
                }
                Act::Keep(keys) => {
                    self.review_keep(&keys);
                    let next = self.claude_review.as_ref().and_then(|r| r.items.iter().find(|i| i.waits()).map(|i| (i.key(), i.blocks[0].file.clone(), i.blocks[0].lines.first().map_or(1, |l| l + 1))));
                    if let Some(r) = self.claude_review.as_mut() {
                        r.open = next.as_ref().map(|n| n.0);
                    }
                    if let Some((_, file, line)) = next.filter(|_| files) {
                        out = Some(ListAct::OpenFileAt(repo.join(file), line));
                    }
                }
                Act::Undo(at) => {
                    if let Some(l) = self.claude_review_action(&repo, crate::history::DiffClick::Hunk(at, crate::history::DiffAct::Discard)) {
                        out = Some(l);
                    }
                }
                Act::Suggest => self.claude_review_suggest(repo.clone(), uid),
                Act::UndoMany(blocks) => {
                    let lose = t!("Ces changements ne sont pas encore dans un commit : ils seront perdus.", "These changes are not in a commit yet: they will be lost.");
                    let (op, msg) = match blocks {
                        // the last block first: the ones above keep their lines
                        Some(mut at) => {
                            let text = self.claude_review.as_ref().map(|r| r.text.as_str()).unwrap_or_default();
                            at.sort_unstable_by(|a, b| b.cmp(a));
                            let ops: Vec<DiffOp> = at.iter().filter_map(|&i| crate::history::hunk_patch(text, i)).map(|patch| DiffOp::Apply { patch, flags: vec!["-R"] }).collect();
                            (DiffOp::Seq(ops), tf!("Annuler ces {} blocs ?\n\n{lose}", "Undo these {} blocks?\n\n{lose}", at.len()))
                        }
                        None => {
                            let tracked: Vec<String> = files_changed.iter().filter(|f| !f.3).map(|f| f.0.clone()).collect();
                            let mut ops = Vec::new();
                            if !tracked.is_empty() {
                                let mut a: Vec<String> = ["restore", "--source=HEAD", "--staged", "--worktree", "--"].map(String::from).to_vec();
                                a.extend(tracked);
                                ops.push(DiffOp::Git(a));
                            }
                            ops.extend(files_changed.iter().filter(|f| f.3).map(|f| DiffOp::Delete(repo.join(&f.0))));
                            (DiffOp::Seq(ops), tf!("Annuler tous les changements ({} fichiers), nouveaux fichiers supprimés ?\n\n{lose}", "Undo all the changes ({} files), new files deleted?\n\n{lose}", files_changed.len()))
                        }
                    };
                    self.confirm = Some(Confirm::DiffOp { msg, label: "undo".into(), op, repo: Some(repo.clone()) });
                }
                Act::Commit(msg, only) => {
                    let cmds = match only {
                        None => vec![vec!["add".into(), "-A".into()], vec!["commit".into(), "-m".into(), msg]],
                        Some(files) => {
                            let mut add: Vec<String> = vec!["add".into(), "--".into()];
                            add.extend(files.iter().cloned());
                            let mut commit: Vec<String> = vec!["commit".into(), "-m".into(), msg, "--".into()];
                            commit.extend(files);
                            vec![add, commit]
                        }
                    };
                    self.git_seq_at(repo.clone(), "commit", cmds);
                    if let Some(r) = self.claude_review.as_mut() {
                        r.proposal = None;
                        r.excluded.clear();
                    }
                    if let Some(f) = &review_file {
                        let _ = std::fs::remove_file(f);
                    }
                }
            }
        }
        out
    }

    /// The journal, read again when its file grew (only while it is shown).
    fn journal_refresh(&self, r: &mut Review) {
        let t = PathBuf::from(&self.claude.term_state.transcript);
        let len = std::fs::metadata(&t).map(|m| m.len()).unwrap_or(0);
        if r.tab == 1 && len > 0 && r.journal_len != len && !r.journal_loading {
            r.journal_loading = true;
            let repo = r.repo.clone();
            self.jobs.spawn(move || JobResult::ClaudeJournal(repo, len, claude_term::journal(&t)));
        }
    }

    pub(in crate::app) fn claude_journal_read(&mut self, repo: PathBuf, len: u64, entries: Vec<claude_term::JournalEntry>) {
        if let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo) {
            r.journal = entries;
            r.journal_len = len;
            r.journal_loading = false;
        }
    }
}

/// « Revue », how much of it was looked at; beside Claude, its journal and ⇱.
fn header(ui: &mut egui::Ui, r: &mut Review, files: bool) {
    let (fg, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let size = egui::vec2(ui.available_width(), 48.0);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        ui.add_space(16.0);
        let tab = |ui: &mut egui::Ui, text: &str, size: f32, on: bool| ui.add(egui::Label::new(RichText::new(text).font(icons::semibold(size)).color(if on { fg } else { weak })).selectable(false).sense(Sense::click()));
        let on = files || r.tab == 0;
        if tab(ui, t!("Revue", "Review"), 19.0, on).clicked() {
            r.tab = 0;
        }
        if !files {
            ui.add_space(8.0);
            if tab(ui, t!("Journal", "Journal"), 13.0, !on).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t!("Ce que Claude a lu, cherché, écrit et lancé pour ta dernière demande", "What Claude read, searched, wrote and ran for your last request")).clicked() {
                r.tab = 1;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(16.0);
            if !files {
                let (kind, tip) = if r.wide { (icons::Layout::Restore, t!("Réduire la revue", "Narrow the review")) } else { (icons::Layout::Maximize, t!("Agrandir la revue", "Widen the review")) };
                if icons::layout_button(ui, kind, tip).clicked() {
                    r.wide = !r.wide;
                }
            }
            let (n, done) = (r.items.len(), r.items.iter().filter(|i| !i.waits()).count());
            if n > 0 {
                ui.label(RichText::new(if done > 1 { tf!("{done} sur {n} relus", "{done} of {n} reviewed") } else { tf!("{done} sur {n} relu", "{done} of {n} reviewed") }).color(weak));
            }
        });
    });
}

/// The changes: those waiting first, the open one with its reasons.
fn changes_ui(ui: &mut egui::Ui, r: &mut Review, lines: &[DiffLine], files: bool, accent: Color32, acts: &mut Vec<Act>) {
    let v = ui.visuals().clone();
    let (fg, weak) = (v.text_color(), v.weak_text_color());
    let (mut adds, mut dels) = (0, 0);
    r.files.iter().for_each(|f| (adds, dels) = (adds + f.1, dels + f.2));
    if !files {
        // what it does, in one sentence, and its figures
        part(ui, Color32::TRANSPARENT, |ui| {
            match r.proposal.as_ref().map(|p| &p.1) {
                Some(p) => {
                    if !p.summary.is_empty() {
                        ui.label(RichText::new(&p.summary).size(15.0).color(fg));
                    }
                    if !p.tests.is_empty() {
                        ui.label(RichText::new(tf!("Tests : {}", "Tests: {}", p.tests)).color(weak));
                    }
                }
                None => {
                    ui.label(RichText::new(t!("Claude n'a pas encore décrit ces changements.", "Claude did not describe these changes yet.")).color(weak));
                    if btn(ui, t!("Lui demander de les décrire", "Ask it to describe them"), None).clicked() {
                        acts.push(Act::Send(t!("Décris tes changements avec florm-review.", "Describe your changes with florm-review.").into()));
                    }
                }
            }
            let n = r.files.len();
            ui.label(RichText::new(tf!("{n} fichier(s), {adds} ligne(s) ajoutée(s), {dels} retirée(s)", "{n} file(s), {adds} line(s) added, {dels} removed")).color(weak));
        });
    }
    if !r.remarks.is_empty() {
        part(ui, icons::mix(v.panel_fill, accent, 0.09), |ui| {
            ui.horizontal(|ui| {
                let n = r.remarks.len();
                ui.label(if n == 1 { t!("1 remarque sur les lignes", "1 remark on the lines").to_string() } else { tf!("{n} remarques sur les lignes", "{n} remarks on the lines") });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if btn(ui, t!("Envoyer à Claude", "Send to Claude"), Some(accent)).clicked() {
                        let mut text = t!("Mes remarques sur tes changements :", "My remarks on your changes:").to_string();
                        for m in &r.remarks {
                            text.push_str(&format!("\n- {}:{} `{}` : {}", m.file, m.line, m.code.trim(), m.text));
                        }
                        acts.push(Act::Send(text));
                        r.remarks.clear();
                        r.sent = true;
                    }
                });
            });
        });
    } else if r.sent {
        part(ui, Color32::TRANSPARENT, |ui| ui.label(RichText::new(t!("Remarques envoyées à Claude : il corrige, la revue se met à jour.", "Remarks sent to Claude: it fixes, the review updates.")).color(ok())));
    }
    let items = std::mem::take(&mut r.items);
    if r.open.is_none() {
        r.open = items.iter().find(|i| i.waits()).map(|i| i.key());
    }
    for item in items.iter().filter(|i| i.waits()).chain(items.iter().filter(|i| !i.waits())) {
        item_ui(ui, r, item, lines, files, accent, acts);
    }
    r.items = items;
}

fn item_ui(ui: &mut egui::Ui, r: &mut Review, item: &Item, lines: &[DiffLine], files: bool, accent: Color32, acts: &mut Vec<Act>) {
    let v = ui.visuals().clone();
    let (fg, weak) = (v.text_color(), v.weak_text_color());
    let (key, waits, b) = (item.key(), item.waits(), &item.blocks[0]);
    let open = r.open == Some(key);
    let (mut at, line) = place(b, lines);
    let n = item.blocks.len();
    if n > 1 {
        at = tf!("{}, {n} endroits", "{}, {n} places", b.file.rsplit('/').next().unwrap_or(&b.file));
    }
    let name = match &item.change {
        Some(c) if !c.title.is_empty() => c.title.clone(),
        _ => tf!("Changement dans {}", "Change in {}", b.file.rsplit('/').next().unwrap_or(&b.file)),
    };
    let fill = if open && waits { icons::mix(v.panel_fill, accent, 0.09) } else { Color32::TRANSPARENT };
    let pad = if open { 14 } else { 11 };
    let fr = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(16, pad)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
        let font = icons::semibold(if open { 15.0 } else { 13.0 });
        let head = ui.horizontal_top(|ui| {
            let (m, _) = ui.allocate_exact_size(egui::vec2(14.0, if open { 20.0 } else { 17.0 }), Sense::hover());
            if waits {
                icons::paint_mark(ui.painter(), m.center(), accent);
            } else {
                icons::paint_line(ui.painter(), m.center(), "check", 14.0, ok());
            }
            ui.add(egui::Label::new(RichText::new(&name).font(font).color(if waits || open { fg } else { weak })).selectable(false).wrap());
        });
        let body = |ui: &mut egui::Ui, space: f32, text: RichText| {
            ui.add_space(space);
            ui.horizontal_top(|ui| {
                ui.add_space(22.0);
                ui.add(egui::Label::new(text).wrap()).on_hover_text(&b.file);
            });
        };
        let mut risk = String::new();
        if let Some(c) = item.change.as_ref() {
            risk = match c.risk.as_str() {
                "high" => t!(", risque élevé", ", high risk").into(),
                "medium" => t!(", risque moyen", ", medium risk").into(),
                _ => String::new(),
            };
        }
        if !open {
            body(ui, 3.0, RichText::new(format!("{at}{risk}")).color(weak));
            return head.response.rect;
        }
        if let Some(c) = &item.change {
            if !c.why.is_empty() {
                body(ui, 6.0, RichText::new(&c.why).line_height(Some(19.0)).color(fg));
            }
            if !c.check.is_empty() {
                body(ui, 6.0, RichText::new(tf!("Vérifié : {}", "Checked: {}", c.check)).line_height(Some(19.0)).color(weak));
            }
        }
        body(ui, 6.0, RichText::new(format!("{at}{risk}")).color(weak));
        // the code is beside: its diff only on demand, for the lines taken away
        let removed = lines[b.at..b.end].iter().any(|l| l.kind == DiffKind::Removed) || n > 1;
        if files && removed {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                let text = if r.diff_open { t!("Masquer le diff", "Hide the diff") } else { t!("Voir le diff", "Show the diff") };
                if ui.link(RichText::new(text).color(weak).underline()).clicked() {
                    r.diff_open = !r.diff_open;
                }
            });
        }
        if !files || (r.diff_open && removed) {
            ui.add_space(8.0);
            egui::Frame::NONE.fill(v.extreme_bg_color).corner_radius(4.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for b in &item.blocks {
                    diff_block(ui, r, lines, b, accent, weak, fg);
                }
            });
        }
        ui.add_space(12.0);
        let what = item.change.as_ref().map(|c| c.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| tf!("le bloc vers la ligne {line}", "the block around line {line}"));
        let note = format!("item:{key}");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.add_space(22.0);
            if waits && btn(ui, t!("Garder", "Keep"), Some(accent)).on_hover_text(t!("C'est relu : plus signalé, nulle part", "Reviewed: no longer marked, anywhere")).clicked() {
                acts.push(Act::Keep(item.blocks.iter().map(|b| b.key).collect()));
            }
            if btn(ui, t!("Annuler", "Undo"), None).on_hover_text(t!("Remettre le code d'avant (demande d'abord)", "Put back the code before it (asks first)")).clicked() {
                acts.push(if n == 1 { Act::Undo(b.at) } else { Act::UndoMany(Some(item.blocks.iter().map(|b| b.at).collect())) });
            }
            if btn(ui, t!("Commenter", "Comment"), None).on_hover_text(t!("Dire à Claude ce qui ne va pas, ou lui demander pourquoi", "Tell Claude what is wrong, or ask it why")).clicked() {
                r.note_at = if r.note_at.as_ref() == Some(&note) { None } else { Some(note.clone()) };
                r.draft.clear();
            }
        });
        if r.note_at.as_ref() == Some(&note) {
            ui.add_space(8.0);
            let te = crate::input::add(ui, egui::TextEdit::singleline(&mut r.draft).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 7)).hint_text(t!("Entrée : envoyer à Claude", "Enter: send to Claude")));
            if !te.has_focus() && !te.lost_focus() {
                te.request_focus();
            }
            if te.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !r.draft.trim().is_empty() {
                    acts.push(Act::Send(tf!("Sur {}:{line} ({what}) : {}", "About {}:{line} ({what}): {}", b.file, r.draft.trim())));
                }
                r.note_at = None;
            }
        }
        head.response.rect
    });
    let rect = fr.response.rect;
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, v.widgets.noninteractive.bg_stroke);
    // folded, the whole row opens it; open, its title folds it
    let hit = if open { fr.inner } else { rect };
    let hr = ui.interact(hit, egui::Id::unique(("review_item", key, files)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if hr.hovered() && !open {
        ui.painter().rect_filled(rect, 0.0, fg.gamma_multiply(0.04));
    }
    if hr.clicked() {
        r.open = if open && !files { Some(0) } else { Some(key) };
        r.diff_open = false;
        if files {
            acts.push(Act::Open(b.file.clone(), line));
        }
    }
}

/// The choices Claude made in the user's place (a click answers), and what it did not check.
fn questions_ui(ui: &mut egui::Ui, r: &mut Review, acts: &mut Vec<Act>) {
    let Some(p) = r.proposal.as_ref().map(|p| p.1.clone()) else { return };
    let (fg, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    if !p.hypotheses.is_empty() {
        part(ui, Color32::TRANSPARENT, |ui| {
            title(ui, t!("Claude te demande", "Claude asks you"));
            for (k, h) in p.hypotheses.iter().enumerate() {
                ui.label(RichText::new(&h.q).line_height(Some(19.0)).color(fg));
                if let Some(a) = r.answered.get(&k) {
                    ui.label(RichText::new(tf!("✔ Envoyé à Claude : {a}", "✔ Sent to Claude: {a}")).color(ok()));
                    continue;
                }
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    let answers: Vec<String> = if h.answers.is_empty() { vec![t!("Oui", "Yes").into(), t!("Non", "No").into()] } else { h.answers.clone() };
                    for label in answers {
                        if btn(ui, &label, None).clicked() {
                            r.answered.insert(k, label.clone());
                            acts.push(Act::Send(tf!("« {} » : {label}.", "“{}”: {label}.", h.q)));
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
    }
    if !p.unverified.is_empty() {
        part(ui, Color32::TRANSPARENT, |ui| {
            title(ui, t!("Pas vérifié par Claude", "Not checked by Claude"));
            for u in &p.unverified {
                ui.label(RichText::new(u).line_height(Some(19.0)).color(weak));
            }
        });
    }
}

/// The commit: the files kept (all at first), the message.
fn commit_ui(ui: &mut egui::Ui, r: &mut Review, accent: Color32, acts: &mut Vec<Act>) {
    part(ui, Color32::TRANSPARENT, |ui| {
        title(ui, "Commit");
        let files = r.files.clone();
        for (path, a, d, _) in &files {
            let mut on = !r.excluded.contains(path);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("−{d}")).color(err()));
                    ui.label(RichText::new(format!("+{a}")).color(ok()));
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                r.excluded.remove(path);
                            } else {
                                r.excluded.insert(path.clone());
                            }
                        }
                        ui.add(egui::Label::new(path.rsplit('/').next().unwrap_or(path)).truncate()).on_hover_text(path);
                    });
                });
            });
        }
        crate::input::add(ui, egui::TextEdit::multiline(&mut r.msg).desired_rows(2).desired_width(f32::INFINITY).hint_text(t!("Message de commit", "Commit message")));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            let kept: Vec<String> = files.iter().map(|f| f.0.clone()).filter(|p| !r.excluded.contains(p)).collect();
            let ready = !r.msg.trim().is_empty() && !kept.is_empty();
            ui.add_enabled_ui(ready, |ui| {
                if btn(ui, "Commit", ready.then_some(accent)).clicked() {
                    let only = (kept.len() < files.len()).then_some(kept);
                    acts.push(Act::Commit(r.msg.trim().to_string(), only));
                    r.msg.clear();
                }
            });
            let label = if r.suggesting { t!("Claude écrit…", "Claude writes…") } else { t!("Proposer", "Suggest") };
            ui.add_enabled_ui(!r.suggesting, |ui| {
                if btn(ui, label, None).on_hover_text(t!("Claude propose un message d'après ces changements", "Claude suggests a message from these changes")).clicked() {
                    acts.push(Act::Suggest);
                }
            });
            if btn(ui, t!("Tout annuler", "Undo all"), None).on_hover_text(t!("Annuler tous ces changements (après confirmation)", "Undo all these changes (after a confirmation)")).clicked() {
                acts.push(Act::UndoMany(None));
            }
        });
    });
}

/// The lines of block `b`, each a click away from a remark (shown under it, or its field).
#[allow(clippy::too_many_arguments)]
fn diff_block(ui: &mut egui::Ui, r: &mut Review, lines: &[DiffLine], b: &Block, accent: Color32, weak: Color32, fg: Color32) {
    let font = egui::FontId::monospace(12.0);
    let row_h = 19.0;
    let light = !ui.visuals().dark_mode;
    ui.add_space(4.0);
    for i in b.at + 1..b.end {
        let l = &lines[i];
        if !matches!(l.kind, DiffKind::Context | DiffKind::Added | DiffKind::Removed) {
            continue;
        }
        let key = format!("{}:{:?}:{:?}", b.file, l.old, l.new);
        let (bg, color) = crate::history::line_colors(l.kind, light, weak, fg);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if let Some(bg) = bg {
            p.rect_filled(egui::Rect::from_min_max(rect.min.round(), rect.max.round()), 0.0, bg);
        }
        if resp.hovered() {
            p.rect_filled(rect, 0.0, accent.gamma_multiply(0.08));
        }
        let has = r.remarks.iter().any(|m| m.key == key);
        if has {
            p.circle_filled(egui::pos2(rect.left() + 10.0, rect.center().y), 3.5, accent);
        }
        p.text(egui::pos2(rect.left() + 20.0, rect.center().y), Align2::LEFT_CENTER, &l.text, font.clone(), color);
        if resp.on_hover_cursor(egui::CursorIcon::Text).on_hover_text(t!("Clic : laisser une remarque à Claude sur cette ligne", "Click: leave a remark for Claude on this line")).clicked() {
            r.note_at = Some(key.clone());
            r.draft = r.remarks.iter().find(|m| m.key == key).map(|m| m.text.clone()).unwrap_or_default();
        }
        if let Some(m) = r.remarks.iter().position(|m| m.key == key) {
            let mut remove = false;
            egui::Frame::NONE.fill(accent.gamma_multiply(0.10)).inner_margin(egui::Margin { left: 10, right: 8, top: 4, bottom: 4 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(t!("Toi :", "You:")).size(12.5).strong());
                    ui.label(RichText::new(&r.remarks[m].text).size(12.5));
                    if ui.small_button(t!("retirer", "remove")).clicked() {
                        remove = true;
                    }
                });
            });
            if remove {
                r.remarks.remove(m);
            }
        }
        if r.note_at.as_deref() == Some(key.as_str()) {
            let (mut save, mut cancel) = (false, false);
            egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 8, top: 4, bottom: 6 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let te = crate::input::add(ui, egui::TextEdit::singleline(&mut r.draft).id(egui::Id::unique("review_note")).desired_width((ui.available_width() - 150.0).max(80.0)).hint_text(t!("Ta remarque sur cette ligne…", "Your remark on this line…")));
                    if !te.has_focus() && !te.lost_focus() {
                        te.request_focus();
                    }
                    save = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if ui.add(filled_button(t!("Ajouter", "Add"), accent)).clicked() {
                        save = true;
                    }
                    if ui.button(t!("Annuler", "Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if save {
                let text = r.draft.trim().to_string();
                r.remarks.retain(|m| m.key != key);
                if !text.is_empty() {
                    r.remarks.push(Remark { key: key.clone(), file: b.file.clone(), line: l.new.or(l.old).unwrap_or(0), code: l.text.get(1..).unwrap_or("").to_string(), text });
                    r.sent = false;
                }
                r.note_at = None;
            } else if cancel {
                r.note_at = None;
            }
        }
    }
    ui.add_space(4.0);
}

/// What Claude did for the last request, one row a tool, the oldest first.
fn journal_ui(ui: &mut egui::Ui, r: &Review, weak: Color32, fg: Color32) {
    let (repo, red, yellow, green, blue) = (&r.repo, err(), warn(), ok(), crate::highlight::blue());
    if r.journal.is_empty() {
        ui.label(RichText::new(if r.journal_loading { t!("Lecture…", "Reading…") } else { t!("Rien pour l'instant.", "Nothing yet.") }).color(weak));
        return;
    }
    let repo_s = format!("{}/", repo.display());
    ui.spacing_mut().item_spacing.y = 2.0;
    for e in &r.journal {
        let (label, color) = if e.blocked { (t!("Bloqué", "Blocked"), red) } else { match e.kind {
            JournalKind::Read => (t!("Lu", "Read"), blue),
            JournalKind::Search => (t!("Cherché", "Searched"), blue),
            JournalKind::Write => (t!("Écrit", "Wrote"), green),
            JournalKind::Run => (t!("Lancé", "Ran"), yellow),
            JournalKind::Agent => (t!("Agent", "Agent"), yellow),
            JournalKind::Other => (t!("Outil", "Tool"), weak),
        } };
        ui.horizontal(|ui| {
            ui.label(RichText::new(since(e.at)).monospace().size(11.5).color(weak));
            let (dot, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, if e.failed { red } else { color });
            ui.label(RichText::new(label.to_uppercase()).size(11.0).strong().color(color));
            let mut what = e.what.strip_prefix(&repo_s).unwrap_or(&e.what);
            // « cd <the repository>; » before a command says nothing here
            for sep in ["; ", " && "] {
                what = what.strip_prefix(&format!("cd {}{sep}", repo.display())).unwrap_or(what);
            }
            // its result at the right, the command taking the rest
            let result = if e.blocked { tf!("bac à sable · {}", "sandbox · {}", e.result) } else if e.failed && e.result.is_empty() { t!("échec", "failed").into() } else { e.result.clone() };
            let rw = if result.is_empty() { 0.0 } else { (ui.available_width() * 0.4).min(220.0) };
            let left = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(egui::vec2((ui.available_width() - rw).max(40.0), 18.0), left, |ui| {
                ui.set_max_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(what).monospace().size(12.5).color(fg)).truncate());
            });
            if !result.is_empty() {
                let c = if e.blocked || e.failed { red } else { weak };
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.set_max_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(result).size(12.0).color(c)).truncate());
                });
            }
        });
    }
}
