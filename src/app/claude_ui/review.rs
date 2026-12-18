//! The review at the right of Claude, for what is not committed in the repository of the
//! conversation: what Claude says of it (`florm-review`), one card per change with its block of
//! diff (a click on a line leaves a remark for Claude), its choices to confirm, what it did not
//! check, the commit; and the journal of what it did for the last request.

use super::*;
use crate::claude_term::{self, JournalKind};
use crate::history::{DiffKind, DiffLine};
use hub::ListAct;

/// What a click in the review asks, done once the review is no longer borrowed.
enum Act {
    Open(String, usize),
    Send(String),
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

/// A block of the diff (its « @@ » line `at`, its lines up to `end`) and the file it is in.
struct Block {
    file: String,
    at: usize,
    end: usize,
}

fn blocks(lines: &[DiffLine], files: &[crate::history::DiffFile]) -> Vec<Block> {
    let mut out = Vec::new();
    for (k, f) in files.iter().enumerate() {
        let end = files.get(k + 1).map_or(lines.len(), |n| n.start);
        let hunks: Vec<usize> = (f.start..end).filter(|&i| lines[i].kind == DiffKind::Hunk).collect();
        for (j, &at) in hunks.iter().enumerate() {
            out.push(Block { file: f.path.clone(), at, end: hunks.get(j + 1).copied().unwrap_or(end) });
        }
    }
    out
}

/// « +1:30 »: minutes and seconds since the request.
fn since(s: i64) -> String {
    format!("+{}:{:02}", s / 60, s % 60)
}

impl App {
    /// The review of conversation `uid`, whose changes are in `repo`: `files` with their lines
    /// + / −, what Claude said of them in `review_file`, its file of messages `transcript`.
    pub(in crate::app) fn claude_review_ui(
        &mut self,
        ui: &mut egui::Ui,
        uid: u64,
        repo: PathBuf,
        files: Vec<(String, u32, u32, bool)>,
        review_file: Option<PathBuf>,
        transcript: Option<PathBuf>,
    ) -> Option<ListAct> {
        let v = ui.visuals().clone();
        let (weak, fg) = (v.weak_text_color(), v.text_color());
        let accent = self.hl.colors.accent;
        let card_bg = self.hl.colors.bg;
        let edge = v.widgets.noninteractive.bg_stroke.color;
        let (green, red, yellow) = (crate::highlight::green(), crate::highlight::red(), crate::highlight::yellow());
        let (adds, dels) = files.iter().fold((0, 0), |(a, d), f| (a + f.1, d + f.2));
        // the journal, read again when its file grew (only while it is shown)
        if let Some(t) = &transcript {
            let len = std::fs::metadata(t).map(|m| m.len()).unwrap_or(0);
            if let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo && r.tab == 1 && r.journal_len != len && !r.journal_loading) {
                r.journal_loading = true;
                let (t, repo) = (t.clone(), repo.clone());
                self.jobs.spawn(move || JobResult::ClaudeJournal(repo, len, claude_term::journal(&t)));
            }
        }
        let r = self.claude_review.as_mut().filter(|r| r.repo == repo)?;
        let mut acts: Vec<Act> = Vec::new();
        // its header, as high as the bar of the conversation: its two tabs, the lines + −
        let size = egui::vec2(ui.available_width(), TAB_STRIP_H);
        let header = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add_space(8.0);
            for (k, label) in [t!("Proposition", "Proposal"), t!("Journal", "Journal")].into_iter().enumerate() {
                let on = r.tab == k as u8;
                let resp = ui.add(egui::Label::new(RichText::new(label).size(13.0).color(if on { fg } else { weak })).sense(Sense::click()));
                if on {
                    let b = resp.rect;
                    ui.painter().hline(b.x_range().expand(4.0), ui.max_rect().bottom() - 1.5, egui::Stroke::new(2.0, accent));
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    r.tab = k as u8;
                }
                ui.add_space(10.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let (icon, tip) = if r.wide { ("⇲", t!("Réduire la revue", "Narrow the review")) } else { ("⇱", t!("Agrandir la revue", "Widen the review")) };
                if ui.add(egui::Button::new(RichText::new(icon).size(14.0)).frame(false)).on_hover_text(tip).clicked() {
                    r.wide = !r.wide;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(format!("−{dels}")).size(12.0).color(red));
                ui.label(RichText::new(format!("+{adds}")).size(12.0).color(green));
            });
        });
        ui.painter().hline(ui.clip_rect().x_range(), header.response.rect.bottom(), egui::Stroke::new(1.0, edge));

        let card = |fill: Color32, stroke: Color32| egui::Frame::NONE.fill(fill).stroke(egui::Stroke::new(1.0, stroke)).corner_radius(8.0).inner_margin(egui::Margin::same(12));
        let section = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text.to_uppercase()).size(11.5).color(weak));
        };
        let chip = |ui: &mut egui::Ui, text: String, color: Color32| {
            // its size known before it is placed, so that the row goes to the line before it; never
            // wider than the panel, cut with « … », the whole of it on hover (in a frame, a long one
            // went past the panel, which grew at every image, under the conversation)
            let room = (ui.max_rect().width() - 16.0).max(40.0);
            let mut job = egui::text::LayoutJob::single_section(text.clone(), egui::TextFormat::simple(egui::FontId::proportional(12.0), color));
            job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let (rect, resp) = ui.allocate_exact_size(galley.size() + egui::vec2(16.0, 4.0), Sense::hover());
            ui.painter().rect_filled(rect, 10.0, icons::mix(card_bg, color, 0.14));
            ui.painter().galley(rect.min + egui::vec2(8.0, 2.0), galley, color);
            resp.on_hover_text(&text);
        };

        egui::ScrollArea::vertical().id_salt(("claude_review", uid)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                if r.tab == 1 {
                    journal_ui(ui, r, &repo, weak, fg, red, yellow, green, accent);
                    return;
                }
                let lines_files = match &r.lines {
                    None => {
                        spinner(ui);
                        return;
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(red));
                        return;
                    }
                    Some(Ok(d)) => d.clone(),
                };
                let (lines, dfiles) = &*lines_files;
                let p = r.proposal.as_ref().map(|p| p.1.clone()).unwrap_or_default();
                let described = r.proposal.is_some();

                // what it does, in one sentence, and its figures
                ui.label(RichText::new(if described { t!("Proposition · prête à relire", "Proposal · ready to review") } else { t!("Changements pas encore décrits par Claude", "Changes not described by Claude yet") }).size(12.0).color(weak));
                if described && !p.summary.is_empty() {
                    ui.label(RichText::new(&p.summary).size(15.5).strong().color(fg));
                } else if !described {
                    if ui.button(t!("Demander à Claude de les décrire", "Ask Claude to describe them")).clicked() {
                        acts.push(Act::Send(t!("Décris tes changements avec florm-review.", "Describe your changes with florm-review.").into()));
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    let n = files.len();
                    chip(ui, if n == 1 { tf!("1 fichier · +{adds} −{dels}", "1 file · +{adds} −{dels}") } else { tf!("{n} fichiers · +{adds} −{dels}", "{n} files · +{adds} −{dels}") }, weak);
                    if !p.tests.is_empty() {
                        chip(ui, tf!("Tests : {}", "Tests: {}", p.tests), green);
                    }
                    if !p.hypotheses.is_empty() {
                        chip(ui, tf!("{} hypothèse(s)", "{} hypothesis(es)", p.hypotheses.len()), yellow);
                    }
                    if !p.unverified.is_empty() {
                        chip(ui, tf!("{} point(s) non vérifié(s)", "{} point(s) not checked", p.unverified.len()), weak);
                    }
                });

                // the changes, one card each: Claude's ones first, then the blocks it did not describe
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    section(ui, t!("Les changements", "The changes"));
                    ui.label(RichText::new(t!("clic sur une ligne : ta remarque", "click on a line: your remark")).size(12.0).color(weak));
                });
                if !r.remarks.is_empty() {
                    card(icons::mix(card_bg, accent, 0.10), icons::mix(card_bg, accent, 0.5)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let n = r.remarks.len();
                            ui.label(RichText::new(if n == 1 { t!("1 remarque sur les lignes", "1 remark on the lines").to_string() } else { tf!("{n} remarques sur les lignes", "{n} remarks on the lines") }).size(13.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add(filled_button(t!("Envoyer à Claude", "Send to Claude"), accent)).clicked() {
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
                    ui.label(RichText::new(t!("✓ Remarques envoyées à Claude : il corrige, la revue se met à jour.", "✓ Remarks sent to Claude: it fixes, the review updates.")).size(12.5).color(green));
                }
                let all = blocks(lines, dfiles);
                let mut cards: Vec<(Option<claude_term::Change>, Vec<&Block>)> = Vec::new();
                let mut shown: HashSet<usize> = HashSet::new();
                for c in &p.changes {
                    if let Some(at) = side::hunk_of(lines, dfiles, &c.file, c.line) {
                        if let Some(b) = all.iter().find(|b| b.at == at) {
                            shown.insert(at);
                            cards.push((Some(c.clone()), vec![b]));
                        }
                    }
                }
                // the blocks it did not describe: one card a file
                for b in all.iter().filter(|b| !shown.contains(&b.at)) {
                    match cards.iter_mut().find(|(c, bs)| c.is_none() && bs[0].file == b.file) {
                        Some((_, bs)) => bs.push(b),
                        None => cards.push((None, vec![b])),
                    }
                }
                if r.open.is_none() {
                    r.open = cards.first().map(|c| c.1[0].at);
                }
                for (c, bs) in cards {
                    let b = bs[0];
                    let open = r.open == Some(b.at);
                    let border = if open { icons::mix(card_bg, accent, 0.55) } else { edge };
                    let fr = egui::Frame::NONE.fill(card_bg).stroke(egui::Stroke::new(1.0, border)).corner_radius(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        // its title: a click folds or unfolds it
                        let head = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&b.file).monospace().size(12.0).color(weak));
                                if let Some((label, color)) = c.as_ref().and_then(|c| match c.risk.as_str() {
                                    "high" => Some((t!("risque élevé", "high risk"), red)),
                                    "medium" => Some((t!("risque moyen", "medium risk"), yellow)),
                                    "low" => Some((t!("risque faible", "low risk"), green)),
                                    _ => None,
                                }) {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(label).size(12.0).color(color)));
                                }
                            });
                            let title = match &c {
                                Some(c) if !c.title.is_empty() => c.title.clone(),
                                _ if bs.len() == 1 => t!("Non décrit · 1 bloc", "Not described · 1 block").to_string(),
                                _ => tf!("Non décrit · {} blocs", "Not described · {} blocks", bs.len()),
                            };
                            ui.label(RichText::new(title).size(14.0).strong().color(if c.is_some() { fg } else { weak }));
                        });
                        let hr = ui.interact(head.response.rect, egui::Id::unique(("review_card", uid, b.at)), Sense::click());
                        if hr.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            r.open = if open { Some(usize::MAX) } else { Some(b.at) };
                        }
                        if !open {
                            return;
                        }
                        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), egui::Stroke::new(1.0, edge));
                        for (k, b) in bs.iter().enumerate() {
                            if k > 0 {
                                ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), egui::Stroke::new(1.0, edge));
                            }
                            diff_block(ui, r, lines, b, uid, accent, weak, fg);
                        }
                        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.0;
                            if let Some(c) = &c {
                                if !c.why.is_empty() {
                                    ui.label(RichText::new(tf!("Pourquoi : {}", "Why: {}", c.why)).size(13.0).color(fg));
                                }
                                if !c.check.is_empty() {
                                    ui.label(RichText::new(tf!("Vérifié : {}", "Checked: {}", c.check)).size(12.5).color(weak));
                                }
                            }
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let line = lines[b.at + 1..b.end].iter().find_map(|l| l.new).unwrap_or(1);
                                if ui.button(t!("Ouvrir dans l'éditeur", "Open in the editor")).clicked() {
                                    acts.push(Act::Open(b.file.clone(), line));
                                }
                                if ui.button(t!("Demander pourquoi", "Ask why")).clicked() {
                                    let what = c.as_ref().map(|c| c.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| tf!("le bloc vers la ligne {line}", "the block around line {line}"));
                                    acts.push(Act::Send(tf!("Pourquoi ce changement dans {} ({what}) ?", "Why this change in {} ({what})?", b.file)));
                                }
                                let undo = if bs.len() == 1 { t!("Annuler ce changement", "Undo this change") } else { t!("Annuler ces changements", "Undo these changes") };
                                if ui.add(egui::Button::new(RichText::new(undo).color(red))).clicked() {
                                    acts.push(if bs.len() == 1 { Act::Undo(b.at) } else { Act::UndoMany(Some(bs.iter().map(|b| b.at).collect())) });
                                }
                            });
                        });
                    });
                    let _ = fr;
                }

                // the choices Claude made in its place: a click sends the answer
                if !p.hypotheses.is_empty() {
                    card(icons::mix(card_bg, yellow, 0.10), icons::mix(card_bg, yellow, 0.45)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.label(RichText::new(t!("Hypothèses à confirmer", "Hypotheses to confirm")).size(14.0).strong().color(yellow));
                        for (k, h) in p.hypotheses.iter().enumerate() {
                            ui.label(RichText::new(&h.q).size(13.0).color(fg));
                            match r.answered.get(&k) {
                                Some(a) => {
                                    ui.label(RichText::new(tf!("✓ Envoyé à Claude : « {a} »", "✓ Sent to Claude: “{a}”")).size(12.5).color(green));
                                }
                                None => {
                                    ui.horizontal_wrapped(|ui| {
                                        let answers: Vec<String> = if h.answers.is_empty() { vec![t!("Oui", "Yes").into(), t!("Non", "No").into()] } else { h.answers.clone() };
                                        for (j, label) in answers.iter().enumerate() {
                                            let b = if j == 0 { filled_button(label.as_str(), yellow) } else { egui::Button::new(label.as_str()) };
                                            if ui.add(b).clicked() {
                                                r.answered.insert(k, label.clone());
                                                acts.push(Act::Send(tf!("« {} » : {label}.", "“{}”: {label}.", h.q)));
                                            }
                                        }
                                    });
                                }
                            }
                        }
                    });
                }
                if !p.unverified.is_empty() {
                    card(card_bg, edge).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(RichText::new(t!("Ce que Claude n'a pas vérifié", "What Claude did not check")).size(14.0).strong().color(fg));
                        for u in &p.unverified {
                            ui.label(RichText::new(format!("• {u}")).size(13.0).color(fg));
                        }
                    });
                }

                // the commit: the files kept (all at first), the message, Commit
                card(card_bg, edge).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(RichText::new("Commit").size(14.0).strong().color(fg));
                    for (path, a, d, _) in &files {
                        let mut on = !r.excluded.contains(path);
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut on, RichText::new(path).monospace().size(12.0)).changed() {
                                if on {
                                    r.excluded.remove(path);
                                } else {
                                    r.excluded.insert(path.clone());
                                }
                            }
                            ui.label(RichText::new(format!("+{a}")).size(12.0).color(green));
                            ui.label(RichText::new(format!("−{d}")).size(12.0).color(red));
                        });
                    }
                    crate::input::add(ui, egui::TextEdit::multiline(&mut r.msg).desired_rows(2).desired_width(f32::INFINITY).hint_text(t!("Message de commit", "Commit message")));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(t!("Tout annuler", "Undo all")).color(red))).on_hover_text(t!("Annuler tous ces changements (après confirmation)", "Undo all these changes (after a confirmation)")).clicked() {
                            acts.push(Act::UndoMany(None));
                        }
                        let label = if r.suggesting { t!("✨ Claude écrit…", "✨ Claude writes…") } else { t!("✨ Proposer", "✨ Suggest") };
                        if ui.add_enabled(!r.suggesting, egui::Button::new(label)).on_hover_text(t!("Claude propose un message d'après ces changements", "Claude suggests a message from these changes")).clicked() {
                            acts.push(Act::Suggest);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let kept: Vec<String> = files.iter().map(|f| f.0.clone()).filter(|p| !r.excluded.contains(p)).collect();
                            let ok = !r.msg.trim().is_empty() && !kept.is_empty();
                            if ui.add_enabled(ok, filled_button("Commit", accent)).clicked() {
                                let only = (kept.len() < files.len()).then_some(kept);
                                acts.push(Act::Commit(r.msg.trim().to_string(), only));
                                r.msg.clear();
                            }
                        });
                    });
                });
            });
        });

        let mut out = None;
        for a in acts {
            match a {
                Act::Open(file, line) => out = Some(ListAct::OpenFileAt(repo.join(file), line)),
                Act::Send(text) => {
                    self.claude_term_send(text);
                }
                Act::Undo(at) => {
                    if let Some(l) = self.claude_review_action(&repo, uid, crate::history::DiffClick::Hunk(at, crate::history::DiffAct::Discard)) {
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
                            let tracked: Vec<String> = files.iter().filter(|f| !f.3).map(|f| f.0.clone()).collect();
                            let mut ops = Vec::new();
                            if !tracked.is_empty() {
                                let mut a: Vec<String> = ["restore", "--source=HEAD", "--staged", "--worktree", "--"].map(String::from).to_vec();
                                a.extend(tracked);
                                ops.push(DiffOp::Git(a));
                            }
                            ops.extend(files.iter().filter(|f| f.3).map(|f| DiffOp::Delete(repo.join(&f.0))));
                            (DiffOp::Seq(ops), tf!("Annuler tous les changements ({} fichiers), nouveaux fichiers supprimés ?\n\n{lose}", "Undo all the changes ({} files), new files deleted?\n\n{lose}", files.len()))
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

    pub(in crate::app) fn claude_journal_read(&mut self, repo: PathBuf, len: u64, entries: Vec<claude_term::JournalEntry>) {
        if let Some(r) = self.claude_review.as_mut().filter(|r| r.repo == repo) {
            r.journal = entries;
            r.journal_len = len;
            r.journal_loading = false;
        }
    }
}

/// The lines of block `b`, each a click away from a remark (shown under it, or its field).
#[allow(clippy::too_many_arguments)]
fn diff_block(ui: &mut egui::Ui, r: &mut Review, lines: &[DiffLine], b: &Block, uid: u64, accent: Color32, weak: Color32, fg: Color32) {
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
            p.rect_filled(rect, 0.0, bg);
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
                    let te = crate::input::add(ui, egui::TextEdit::singleline(&mut r.draft).id(egui::Id::unique(("review_note", uid))).desired_width((ui.available_width() - 150.0).max(80.0)).hint_text(t!("Ta remarque sur cette ligne…", "Your remark on this line…")));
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
#[allow(clippy::too_many_arguments)]
fn journal_ui(ui: &mut egui::Ui, r: &Review, repo: &Path, weak: Color32, fg: Color32, red: Color32, yellow: Color32, green: Color32, accent: Color32) {
    ui.label(RichText::new(t!("Ce que Claude a lu, cherché, écrit et lancé pour ta dernière demande, lu par Florm dans son fichier de messages.", "What Claude read, searched, wrote and ran for your last request, read by Florm in its file of messages.")).size(12.5).color(weak));
    if r.journal.is_empty() {
        ui.label(RichText::new(if r.journal_loading { t!("Lecture…", "Reading…") } else { t!("Rien pour l'instant.", "Nothing yet.") }).color(weak));
        return;
    }
    let repo_s = format!("{}/", repo.display());
    ui.spacing_mut().item_spacing.y = 2.0;
    for e in &r.journal {
        let (label, color) = if e.blocked { (t!("Bloqué", "Blocked"), red) } else { match e.kind {
            JournalKind::Read => (t!("Lu", "Read"), accent),
            JournalKind::Search => (t!("Cherché", "Searched"), accent),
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
