//! What Claude did, shown beside the files: the words « changé par Claude » above a file it
//! changed, and its conversations as rows of their project in the tree.

use super::*;
use hub::ListAct;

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

    /// At the right of the conversation `uid`, when it works in a Git repository: the files changed
    /// there, as in the Git view (its letter, its name, its lines + / −). A click opens one, right
    /// click shows its changes.
    pub(in crate::app) fn claude_changes_ui(&self, ui: &mut egui::Ui, uid: u64) -> Option<ListAct> {
        let (repo, st) = self.claude_repo_status(uid)?;
        let weak = ui.visuals().weak_text_color();
        let mut act = None;
        // its header as the one of the conversations: as high as the bar of the conversation
        let size = egui::vec2(ui.available_width(), TAB_STRIP_H);
        let header = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add_space(10.0);
            let n = st.entries.len();
            let label = if n == 0 { t!("Aucun fichier modifié", "No file changed").to_string() } else if n == 1 { t!("1 fichier modifié", "1 file changed").to_string() } else { tf!("{n} fichiers modifiés", "{n} files changed") };
            ui.label(RichText::new(label).size(12.0).color(weak));
        });
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().hline(ui.clip_rect().x_range(), header.response.rect.bottom(), line);
        egui::ScrollArea::vertical().id_salt(("claude_changes", uid)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Frame::NONE.inner_margin(egui::Margin { left: 6, right: 8, top: 4, bottom: 4 }).show(ui, |ui| {
                for e in &st.entries {
                    let letter = if e.y != ' ' && e.y != '?' { e.y } else if e.x == '?' { '?' } else { e.x };
                    let (a1, d1) = st.unstaged_stats.get(&e.path).copied().unwrap_or((Some(0), Some(0)));
                    let (a2, d2) = st.staged_stats.get(&e.path).copied().unwrap_or((Some(0), Some(0)));
                    let add = |a: Option<u32>, b: Option<u32>| Some(a? + b?);
                    let stats = (st.unstaged_stats.contains_key(&e.path) || st.staged_stats.contains_key(&e.path)).then(|| (add(a1, a2), add(d1, d2)));
                    let path = repo.join(&e.path);
                    let r = crate::app::git_view::file_row(ui, letter, &e.path, stats);
                    if r.clicked() {
                        act = Some(ListAct::OpenFile(path.clone()));
                    }
                    r.context_menu(|ui| {
                        if ui.button(t!("Ouvrir", "Open")).clicked() {
                            act = Some(ListAct::OpenFile(path.clone()));
                            ui.close();
                        }
                        if ui.button(t!("± Voir ses changements (git diff)", "± See its changes (git diff)")).clicked() {
                            act = Some(ListAct::DiffFile(path.clone()));
                            ui.close();
                        }
                    });
                }
            });
        });
        act
    }
}
